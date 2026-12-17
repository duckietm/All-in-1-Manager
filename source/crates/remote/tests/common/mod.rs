//! The golden files: a scenario runs against the recording server, and what the step sent must equal the golden file
//! `tests/golden/<name>.txt` byte for byte. They say what the installer sends today, so that a change to one command
//! cannot quietly change another; when a change is meant, the files are rewritten with `AIO_UPDATE_GOLDEN=1`.

#![allow(dead_code)]

use std::future::Future;
use std::path::PathBuf;

use aio_remote::recorder::Recorder;
use aio_remote::CommandResult;

pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

/// Ignores what a step logs.
pub fn log(_: &str) {}

/// Runs `scenario` against a fresh recorder (answered by `respond`) and compares the record with the golden file.
/// An error is written as "!!! <message>", so that a step that gives up is held by the file as well.
pub async fn check<F, Fut, T>(name: &str, respond: Option<Box<dyn Fn(&str, &str, Option<&str>) -> CommandResult + Send + Sync>>, scenario: F)
where
    F: FnOnce(std::sync::Arc<Recorder>) -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let recorder = Recorder::new();
    if let Some(respond) = respond {
        recorder.set_responder(respond);
    }
    let recorder = std::sync::Arc::new(recorder);
    if let Err(error) = scenario(recorder.clone()).await {
        recorder.note(&format!("!!! {error}"));
    }
    compare(name, &recorder.text());
}

/// Compares a text with the golden file and points at the first difference.
pub fn compare(name: &str, actual: &str) {
    let path = golden_dir().join(format!("{name}.txt"));
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}\n\nThere is no golden file for {name} yet. If this scenario is new, write it with:\n  \
             AIO_UPDATE_GOLDEN=1 cargo test --workspace\nand read the file it writes before committing it.",
            path.display()
        )
    });
    if expected == actual {
        return;
    }
    // AIO_UPDATE_GOLDEN=1 cargo test: after an intended change, write the new output over the golden file (review the diff).
    if std::env::var_os("AIO_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/golden-actual");
    let _ = std::fs::create_dir_all(&out);
    let _ = std::fs::write(out.join(format!("{name}.txt")), actual);
    let line = expected.lines().zip(actual.lines()).position(|(e, a)| e != a).unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
    panic!(
        "{name}: what the step sends differs from the golden file at line {}\n  golden: {:?}\n  now:    {:?}\n\n\
         The whole output is in target/golden-actual/{name}.txt: compare it with\n  \
         source/crates/remote/tests/golden/{name}.txt\n\
         If this change is meant, read that diff, then write the new text over the golden file with:\n  \
         AIO_UPDATE_GOLDEN=1 cargo test --workspace",
        line + 1,
        expected.lines().nth(line).unwrap_or("<end>"),
        actual.lines().nth(line).unwrap_or("<end>")
    );
}

/// A responder that answers commands containing `needle` with `output`, others with nothing.
pub fn answer(pairs: &'static [(&'static str, &'static str)]) -> Option<Box<dyn Fn(&str, &str, Option<&str>) -> CommandResult + Send + Sync>> {
    Some(Box::new(move |_kind: &str, command: &str, _stdin: Option<&str>| {
        pairs.iter().find(|(needle, _)| command.contains(needle)).map(|(_, output)| CommandResult::ok(output)).unwrap_or_default()
    }))
}
