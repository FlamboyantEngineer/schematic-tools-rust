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
