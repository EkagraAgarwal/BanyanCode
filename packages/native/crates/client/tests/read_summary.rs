use banyan_client::git::{Git, Scope};
use banyan_client::read::summary::*;
use banyan_client::sample::Sample;
#[test]
fn show() {
    let sample = Sample::make(1_780_000_000_000.0).unwrap();
    let changes = Git::open(sample.repo()).unwrap().changes(Scope::Uncommitted).unwrap();
    let facts = read_all(&changes.iter().collect::<Vec<_>>());
    for f in &facts {
        println!("{} {:?} {:?}", f.path, f.area, f.seen.iter().map(|s| (&s.fact, s.place.label())).collect::<Vec<_>>());
    }
    let why = Why::new(
        WhyKind::Request,
        "Add passkey sign-in to Harbor. Keep password sign-in working and tell people what to do on devices without a passkey.",
    );
    let run = Tested::Runs(vec![Run {
        command: "bun test src/auth".into(),
        passed: Some(true),
        counts: Some((18, 0)),
        at: 1.0,
        stale: true,
    }]);
    for (form, _) in Form::ALL {
        println!("=====\n{}", write(form, &facts, None, why.as_ref(), &run).text());
    }
}
