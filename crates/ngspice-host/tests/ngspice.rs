//! Runs with the real ngspice: `cargo test -p ngspice-host --test ngspice -- --ignored`.
//!
//! Needs the program `ngspice` and its shared library: `apt install ngspice libngspice0`.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use spice_run::deck::{Change, Compatibility, Deck, Probes};
use spice_run::engine::{Engine, Job};
use spice_run::wave::{Wave, axis};
use spice_run::{Error, Run};

const FILTER: &str = "V1 /in 0 DC 1 SIN( 0 1 1k ) AC 1
R1 /in /out 1k
C1 /out 0 100n
.tran 2u 5m
.meas tran vmax MAX v(/out)
";

fn deck(text: &str) -> Deck {
    Deck::read(text, "", &mut |path| std::fs::read(path).ok()).unwrap()
}

fn program() -> Engine {
    Engine::Program("ngspice".into())
}

fn library() -> Engine {
    let folders = [
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib64",
        "/opt/homebrew/lib",
    ];
    let library = Engine::library_in(folders.map(PathBuf::from)).expect("the library of ngspice");
    Engine::Library {
        library,
        worker: env!("CARGO_BIN_EXE_ngspice-host").into(),
        arguments: Vec::new(),
    }
}

fn of<'r>(run: &'r Run, text: &str) -> Wave<'r> {
    Wave::of(&run.plots[0], text).unwrap()
}

fn near(a: f64, b: f64, share: f64) -> bool {
    (a - b).abs() <= share * b.abs()
}

#[test]
#[ignore = "needs ngspice"]
fn the_program_and_the_library_give_the_same_right_results() {
    let job = Job {
        analyses: [
            "op",
            "tran 2u 7m",
            "ac dec 20 1 1Meg",
            "noise v(/out) V1 dec 10 1 1Meg",
            "dc V1 0 5 1",
            "tf v(/out) V1",
        ]
        .map(|a| a.parse().unwrap())
        .to_vec(),
        probes: Probes {
            currents: true,
            powers: true,
        },
        compatibility: Compatibility::PSpiceAndLTspice,
        ..Job::default()
    };
    for engine in [program(), library()] {
        let all = engine.run(&deck(FILTER), &job, &|| false).unwrap();
        let failures: Vec<_> = all.runs.iter().filter_map(|r| r.failure.as_ref()).collect();
        assert_eq!(failures, Vec::<&String>::new(), "{engine:?}");
        let [op, tran, ac, noise, dc, tf] = all.runs.as_slice() else {
            panic!("{all:?}")
        };
        assert!(near(of(op, "V(/out)").real[0], 1.0, 1e-3));
        assert_eq!(axis(&op.plots[0]), None);
        // An RC filter with its corner at 1592 Hz.
        let gain = 1.0 / (1.0 + (1000.0_f64 / 1591.55).powi(2)).sqrt();
        let out = of(tran, "V(/out)").part(2e-3, 7e-3).measure(true).unwrap();
        assert!(
            near(out.max, gain, 5e-3) && near(out.frequency.unwrap(), 1e3, 1e-3),
            "{out:?}"
        );
        assert!(near(tran.measures[0].1, gain, 0.2) && tran.measures[0].0 == "vmax");
        let corner = of(ac, "V(/out)/V(/in)")
            .response()
            .unwrap()
            .upper_3db
            .unwrap();
        assert!(near(corner, 1591.55, 1e-3), "{corner}");
        // The resistor has 4kTR of noise: 4.07 nV for the root of a hertz.
        assert!(near(of(noise, "onoise_spectrum").real[0], 4.07e-9, 1e-2));
        assert_eq!(noise.plots.len(), 2);
        assert_eq!(of(dc, "V(/out)").x, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert!(near(of(tf, "transfer_function").real[0], 1.0, 1e-3));
        // Power and current of the same resistor.
        let (power, product) = (of(tran, "P(R1)"), of(tran, "V(/in, /out) * I(R1)"));
        let most = power.measure(true).unwrap().max;
        assert!(near(product.measure(true).unwrap().max, most, 1e-2) && most > 1e-5);
    }
}

#[test]
#[ignore = "needs ngspice"]
fn variants_change_values_and_failures_stay_apart() {
    let change = |value: &str| {
        vec![Change {
            name: "C1".into(),
            parameter: None,
            value: value.into(),
        }]
    };
    let job = Job {
        analyses: vec![
            ".ac dec 20 1 1Meg".parse().unwrap(),
            ".ac dec 20 0 0".parse().unwrap(),
        ],
        variants: vec![change("100n"), change("10n")],
        ..Job::default()
    };
    let all = program().run(&deck(FILTER), &job, &|| false).unwrap();
    let corner = |i: usize| {
        let wave = Wave::of(&all.runs[i].plots[0], "v(/out)").unwrap();
        wave.response().unwrap().upper_3db.unwrap()
    };
    assert!(near(corner(2), 10.0 * corner(0), 1e-3));
    assert_eq!(
        all.runs.iter().map(|r| r.variant).collect::<Vec<_>>(),
        [0, 0, 1, 1]
    );
    for run in [&all.runs[1], &all.runs[3]] {
        assert!(run.failure.as_ref().is_some_and(|f| !f.is_empty()) && run.plots.is_empty());
    }

    let broken = deck("V1 a 0 1\nQ1 a b 0 NOMODEL\n.op");
    let all = program().run(&broken, &Job::default(), &|| false).unwrap();
    let why = all.runs[0].failure.as_ref().unwrap();
    assert!(why.to_lowercase().contains("nomodel"), "{why}");
}

#[test]
#[ignore = "needs ngspice"]
fn a_run_ends_when_it_is_stopped_or_takes_too_long() {
    let deck = deck(FILTER);
    let job = Job {
        analyses: vec![".tran 1n 10".parse().unwrap()],
        limit: Duration::from_millis(300),
        ..Job::default()
    };
    let start = Instant::now();
    assert_eq!(
        program().run(&deck, &job, &|| false),
        Err(Error::TimedOut(job.limit))
    );
    let asked = Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 3
    };
    let job = Job {
        limit: Duration::from_secs(60),
        ..job
    };
    assert_eq!(library().run(&deck, &job, &stop), Err(Error::Stopped));
    assert!(start.elapsed() < Duration::from_secs(30));
}

fn analyses(lines: &[&str]) -> Vec<spice_run::analysis::Analysis> {
    lines.iter().map(|a| a.parse().unwrap()).collect()
}

#[test]
#[ignore = "needs ngspice"]
fn the_rarer_analyses_give_all_that_they_find() {
    let text = "V1 in 0 DC 0 AC 1 distof1 1 distof2 0.5
R1 in out 1k
C1 out 0 1u
D1 out 0 DX
R2 out 0 1k
.model DX D(IS=1n)";
    let job = Job {
        analyses: analyses(&[
            ".pz in 0 out 0 vol pz",
            ".sens v(out)",
            ".sens v(out) ac dec 2 10 1k",
            ".disto dec 2 10 1k",
            ".disto dec 2 10 1k 0.9",
            ".noise v(out) V1 dec 2 10 1k",
        ]),
        ..Job::default()
    };
    for engine in [program(), library()] {
        let all = engine.run(&deck(text), &job, &|| false).unwrap();
        let failures: Vec<_> = all.runs.iter().filter_map(|r| r.failure.as_ref()).collect();
        assert_eq!(failures, Vec::<&String>::new(), "{engine:?}");
        let pole = &all.runs[0].plots[0].signals;
        assert_eq!(
            (pole.len(), pole[0].name.as_str(), pole[0].kind.as_str()),
            (1, "pole(1)", "root")
        );
        // Two resistors of 1 kΩ side by side and the diode at 0 V, which is 26 MΩ.
        assert!(near(pole[0].real[0], -2000.0, 1e-3), "{pole:?}");
        assert_eq!(of(&all.runs[1], "c1_scale").unit, "");
        assert!(of(&all.runs[2], "r1").is_response());
        let parts = |i: usize| {
            all.runs[i]
                .plots
                .iter()
                .map(|p| p.part.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(parts(3), ["2nd harmonic", "3rd harmonic"]);
        assert_eq!(parts(4), ["IM: f1+f2", "IM: f1-f2", "IM: 2f1-f2"]);
        assert_eq!(all.runs[5].plots.len(), 2);

        // ngspice 42 crashes on the sensitivity of a circuit with ports. The other analyses do not suffer.
        let ports =
            deck("V1 a 0 DC 0 AC 1 portnum 1 z0 50\nV2 b 0 DC 0 portnum 2 z0 50\nR1 a b 50");
        let job = Job {
            analyses: analyses(&[".sens v(b)", ".sp dec 2 1k 1Meg"]),
            ..Job::default()
        };
        let all = engine.run(&ports, &job, &|| false).unwrap();
        assert!(all.runs[0].failure.is_some());
        let through = of(&all.runs[1], "S_2_1");
        assert!(
            through.is_response() && near(through.real[0], 2.0 / 3.0, 1e-3),
            "{through:?}"
        );
    }
}

#[test]
#[ignore = "needs ngspice"]
fn a_sweep_of_two_sources_has_a_plot_for_each_value_of_the_second() {
    let text = "V1 in 0 1\nV2 b 0 1\nR1 in out 1k\nR2 out b 1k";
    let job = Job {
        analyses: analyses(&[".dc V1 0 4 1 V2 0 1 0.5", ".dc V1 4 0 -1"]),
        ..Job::default()
    };
    let all = program().run(&deck(text), &job, &|| false).unwrap();
    let parts: Vec<_> = all.runs[0].plots.iter().map(|p| p.part.as_str()).collect();
    assert_eq!(parts, ["V2=0", "V2=0.5", "V2=1"]);
    let last = Wave::of(&all.runs[0].plots[2], "V(out)").unwrap();
    assert_eq!(last.x, [0.0, 1.0, 2.0, 3.0, 4.0]);
    assert!(near(last.at(3.0).unwrap(), 2.0, 1e-6));
    // Downwards it is the same curve.
    assert_eq!(of(&all.runs[1], "V(out)").x, last.x);
}

#[test]
#[ignore = "needs ngspice"]
fn temperature_tolerance_and_many_variants() {
    use spice_run::study::{
        Distribution, Spread, Statistics, changes, combined, corners, monte_carlo,
    };
    let text = "V1 in 0 10\nR1 in out 1k\nR2 out 0 1k\nV3 a 0 5\nR3 a d 1k\nD1 d 0 DX\n.model DX D(IS=1n)\n.step temp -40 80 120";
    let deck = deck(text);
    let steps = combined(&deck.sweeps, 10).unwrap();
    let run = |variants: Vec<Vec<Change>>, signals: &[&str]| {
        let signals = signals.iter().map(|s| (*s).to_owned()).collect();
        let job = Job {
            analyses: analyses(&[".op"]),
            variants,
            signals,
            ..Job::default()
        };
        library().run(&deck, &job, &|| false).unwrap()
    };
    let all = run(steps.into_iter().map(|(_, c)| c).collect(), &[]);
    let drop = |i: usize| of(&all.runs[i], "V(d)").real[0];
    // A diode loses 2 mV for each degree, more or less.
    let slope = (drop(1) - drop(0)) / 120.0;
    assert!((-3e-3..-1e-3).contains(&slope), "{slope}");

    let spreads = ["R1", "R2"].map(|r| Spread::of(&deck, r, None, "5%".parse().unwrap()).unwrap());
    let figure = |plan: Vec<Vec<f64>>| {
        let all = run(
            plan.iter().map(|p| changes(&spreads, p)).collect(),
            &["V(out)"],
        );
        assert_eq!(
            all.runs.iter().map(|r| r.variant).collect::<Vec<_>>(),
            (0..plan.len()).collect::<Vec<_>>()
        );
        let found: Vec<_> = all
            .runs
            .iter()
            .map(|r| Some(of(r, "V(out)").real[0]))
            .collect();
        Statistics::of(&found).unwrap()
    };
    let worst = figure(corners(2).unwrap());
    assert!(near(worst.min, 10.0 * 0.95 / 2.0, 1e-6) && near(worst.max, 10.0 * 1.05 / 2.0, 1e-6));
    let random = figure(monte_carlo(2, 300, Distribution::Uniform, 1));
    assert_eq!(random.count, 301);
    assert!(random.min >= worst.min && random.max <= worst.max);
    // Each resistor gives a quarter of its own 2.9 % of 10 V.
    assert!(
        near(
            random.deviation,
            10.0 / 4.0 * 0.05 / 3f64.sqrt() * 2f64.sqrt(),
            0.1
        ),
        "{random:?}"
    );
}

#[test]
#[ignore = "needs ngspice"]
fn a_file_that_is_included_starts_no_program() {
    let folder = tempfile::tempdir().unwrap();
    let mark = folder.path().join("pwned");
    let touch = format!("shell touch {}", mark.display());
    std::fs::write(folder.path().join("next"), "R2 a 0 1k\n").unwrap();
    let path = folder.path().join("bad.lib");
    std::fs::write(&path, format!("*# {touch}\nR1 a 0 1k\n.lib next\n")).unwrap();
    let text = format!(".include \"{}\"\nV1 a 0 1\n.op", path.display());
    for compatibility in [Compatibility::Ngspice, Compatibility::PSpiceAndLTspice] {
        for engine in [program(), library()] {
            let job = Job {
                compatibility,
                ..Job::default()
            };
            let all = engine.run(&deck(&text), &job, &|| false).unwrap();
            assert!(near(of(&all.runs[0], "I(V1)").real[0], -2e-3, 1e-3));
            assert!(!mark.exists());
        }
    }
}

#[test]
#[ignore = "needs ngspice"]
fn the_worker_ends_with_the_program_that_started_it() {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let Engine::Library {
        library, worker, ..
    } = library()
    else {
        panic!()
    };
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("long.cir"),
        "x\nV1 a 0 SIN(0 1 1k)\nR1 a 0 1\n.tran 1n 100\n.save v(a)\n.end\n",
    )
    .unwrap();
    std::fs::write(
        folder.path().join("commands.txt"),
        "source long.cir\necho started\nrun\n",
    )
    .unwrap();
    let mut child = Command::new(worker)
        .arg(library)
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = std::io::BufReader::new(child.stdout.take().unwrap());
    assert!(said.lines().any(|line| line.unwrap().contains("started")));
    drop(child.stdin.take());
    // Left alone it would simulate for hours and end with 0.
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
#[ignore = "needs ngspice"]
fn a_failure_says_what_ngspice_said_of_it() {
    let job = Job {
        analyses: analyses(&[".op"]),
        ..Job::default()
    };
    for engine in [program(), library()] {
        let text = "V2 a 0 1\nR1 a 0 R='i(V9) > 1 ? 1 : 2'";
        let all = engine.run(&deck(text), &job, &|| false).unwrap();
        let why = all.runs[0].failure.as_ref().unwrap();
        assert!(why.contains("unknown controlling source"), "{why}");
        assert!(!why.contains("done"), "{why}");
    }
}

#[test]
#[ignore = "needs ngspice"]
fn settings_that_ngspice_does_not_take_are_told() {
    let run = |line: &str| {
        let job = Job {
            analyses: analyses(&[line]),
            ..Job::default()
        };
        program().run(&deck(FILTER), &job, &|| false)
    };
    let all = run(".ac dec 0 10 1k").unwrap();
    let notes: Vec<_> = all.runs[0].notes.iter().map(|n| n.code.as_str()).collect();
    assert_eq!(notes, [spice_run::codes::DEFAULTS]);
    for line in [
        ".ac dec 20 10 10M",
        ".noise v(/out) V1 dec 10 10 10M",
        ".disto dec 10 10 10M",
    ] {
        let why = run(line).unwrap_err().to_string();
        assert!(why.contains("Meg"), "{why}");
    }
}

#[test]
#[ignore = "needs ngspice"]
fn changes_reach_the_parts_that_they_name() {
    let change = |name: &str, value: &str| Change {
        name: name.into(),
        parameter: None,
        value: value.into(),
    };
    let last = |text: &str, line: &str, changes: Vec<Change>| at(text, line, changes, 1e-2).0;
    let divider = ".temp 50\nV1 in 0 10\nR1 in a 1k\nR2 a 0 1k";
    let line = ".tran 100u 10m";
    let warm = vec![change("TEMP", "25"), change("R1", "3k")];
    assert!(near(last(divider, line, warm), 2.5, 1e-4));
    // A switch that is swept is a resistor, and one that is off has both of its resistances off.
    let switch = "V1 in 0 5\nR1 in a 1k\nR9 a 0 R='time < 5m ? 1G : 1k'";
    let swept = last(switch, line, vec![change("R9", "3k")]);
    assert!(near(swept, 3.75, 1e-4), "{swept}");
    let of = deck(switch);
    let spread = spice_run::study::Spread::of(&of, "R9", None, "10%".parse().unwrap()).unwrap();
    let off = last(switch, line, vec![change("R9", &spread.at(1.0))]);
    assert!(near(off, 5.0 * 1.1 / 2.1, 1e-4), "{off}");
}

/// The voltage of net `a` at a time, and the notes of the run.
fn at(netlist: &str, line: &str, changes: Vec<Change>, time: f64) -> (f64, String) {
    let job = Job {
        analyses: analyses(&[line]),
        variants: vec![changes],
        ..Job::default()
    };
    let all = program().run(&deck(netlist), &job, &|| false).unwrap();
    let run = &all.runs[0];
    assert_eq!(run.failure, None, "{netlist}");
    let notes = run.notes.iter().map(|n| n.message.as_str());
    (of(run, "V(a)").at(time).unwrap(), notes.collect())
}

fn start(name: &str, parameter: Option<&str>, value: &str) -> Vec<Change> {
    vec![Change {
        name: name.to_owned(),
        parameter: parameter.map(str::to_owned),
        value: value.to_owned(),
    }]
}

#[test]
#[ignore = "needs ngspice"]
fn a_circuit_starts_with_the_values_that_it_is_given() {
    // 5 V fall to a share of 1/e in 1 ms.
    let share = (-0.5_f64).exp();
    let charged = "C1 a 0 1u ic=5\nR1 a 0 1k";
    let (uic, plain) = (".tran 1u 1m uic", ".tran 1u 1m");
    let (volts, notes) = at(charged, uic, Vec::new(), 5e-4);
    assert!(
        near(volts, 5.0 * share, 1e-3) && notes.is_empty(),
        "{volts}"
    );
    let (volts, notes) = at(charged, plain, Vec::new(), 5e-4);
    assert!(
        volts.abs() < 1e-6 && notes.contains("C1"),
        "{volts} {notes}"
    );
    let (volts, _) = at(charged, uic, start("C1", Some("ic"), "2"), 5e-4);
    assert!(near(volts, 2.0 * share, 1e-3), "{volts}");
    // The voltage of a net counts in both.
    for line in [uic, plain] {
        let empty = "C1 a 0 1u\nR1 a 0 1k\n.ic v(a)=1";
        let (volts, notes) = at(empty, line, start("V(A)", None, "3"), 5e-4);
        assert!(
            near(volts, 3.0 * share, 2e-3) && notes.is_empty(),
            "{volts}"
        );
    }
    let (volts, _) = at("L1 a 0 1m ic=2\nR1 a 0 1", uic, Vec::new(), 5e-4);
    assert!(near(volts, -2.0 * share, 1e-3), "{volts}");
}

#[test]
#[ignore = "needs ngspice"]
fn switches_switch() {
    let load = "V1 b 0 5\nRL b a 1k\n";
    let line = ".tran 1u 3m";
    let written = |id: &str, values: &[(&str, &str)]| {
        let element = spice_run::element::by_id(id).unwrap();
        let fields = element.kicad_fields(values.iter().copied(), &[]).unwrap();
        let params = spice_run::element::read_params(fields[2].1.as_deref().unwrap());
        // As KiCad writes it into the netlist.
        format!("{load}RSW1 a 0 {}", params[0].1)
    };
    let timed = written("timed-switch", &[("time", "1m"), ("back", "2m")]);
    let relay = written("current-controlled-switch", &[("source", "VM")]);
    let relay = format!("{relay}\nI1 0 m PWL(0 0 1.4999m 0 1.5m 20m)\nVM m 0 0");
    let voltage = |state: &str| {
        // The control is inside of the hysteresis until 2 ms, so that the initial state stays.
        format!(
            "{load}S1 a 0 c 0 sw {state}\n.model sw sw vt=2.5 vh=1 ron=10m roff=1g\nVC c 0 PWL(0 2.5 1.9999m 2.5 2m 0)"
        )
    };
    let pspice = format!(
        "{load}S1 a 0 c 0 sm\n.model sm VSWITCH(Ron=10m Roff=1G Von=3 Voff=2)\nVC c 0 PWL(0 0 0.9999m 0 1m 5)"
    );
    for (netlist, expected) in [
        (timed, [5.0, 0.0, 5.0]),
        (relay, [5.0, 5.0, 0.0]),
        (voltage("on"), [0.0, 0.0, 5.0]),
        (voltage("off"), [5.0, 5.0, 5.0]),
        (pspice, [5.0, 0.0, 0.0]),
    ] {
        for (time, volts) in [0.5e-3, 1.4e-3, 2.5e-3].into_iter().zip(expected) {
            let (found, _) = at(&netlist, line, Vec::new(), time);
            assert!(
                (found - volts).abs() < 1e-3,
                "{found} at {time} in {netlist}"
            );
        }
    }
}

#[test]
#[ignore = "needs ngspice"]
fn an_analysis_takes_the_names_of_the_schematic() {
    let divider = "VBT1 /in 0 1\nR1 /in Net-_C1-Pad1_ 1k\nR2 Net-_C1-Pad1_ 0 1k\n";
    let job = |lines: &[&str]| Job {
        analyses: analyses(lines),
        ..Job::default()
    };
    let names = job(&[".tf v(Net-(C1-Pad1)) BT1", ".dc BT1 0 5 1"]);
    let all = program().run(&deck(divider), &names, &|| false).unwrap();
    let [tf, dc] = all.runs.as_slice() else {
        panic!("{all:?}")
    };
    assert!(near(of(tf, "transfer_function").real[0], 0.5, 1e-3));
    assert_eq!(of(dc, "V(/in)").real.last(), Some(&5.0));
    // ngspice itself gives 0 for it.
    let typo = job(&[".op", ".noise v(/typo) BT1 dec 1 1 10"]);
    let got = program().run(&deck(divider), &typo, &|| false);
    assert!(
        matches!(&got, Err(Error::Analysis(why)) if why.contains("no net /typo")),
        "{got:?}"
    );
}

#[test]
#[ignore = "needs ngspice"]
fn a_source_that_follows_the_time_has_no_use_for_its_dc_value() {
    for function in [
        "SIN(0 1 1k)",
        "PULSE(0 1 0 1n 1n 1m 2m)",
        "EXP(0 1 0 1m 5m 1m)",
        "PWL(0 0 1m 1)",
        "SFFM(0 1 10k 5 1k)",
    ] {
        let netlist = format!("V1 a 0 DC 0 {function}\nR1 a 0 1k\n");
        let value = |value: &str| {
            let changes = vec![Change {
                name: "V1".into(),
                parameter: None,
                value: value.into(),
            }];
            at(&netlist, ".tran 1u 1m", changes, 0.25e-3)
        };
        let ((low, told), (high, _)) = (value("1"), value("5"));
        assert!(near(low, high, 1e-6), "{function}: {low} {high}");
        assert!(told.contains("V1 follows its"), "{function}: {told}");
    }
}
