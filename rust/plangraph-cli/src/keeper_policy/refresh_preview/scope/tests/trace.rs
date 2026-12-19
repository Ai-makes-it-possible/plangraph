//! Keep exception details raised by a future and caught by Keeper.
use super::Python;

pub(super) fn exercise_caught_worker_trace(py: &Python) {
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .method("Store", &[&none])
        .unwrap();
    let build = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("MergeRefresh")
        .unwrap()
        .attr("_build")
        .unwrap();
    let future = py
        .module("concurrent.futures")
        .unwrap()
        .method("Future", &[])
        .unwrap();
    let failure = builtins
        .method(
            "RuntimeError",
            &[&py.text("fixture deploy worker failed").unwrap()],
        )
        .unwrap();
    future.method("set_exception", &[&failure]).unwrap();
    let capture = py.module("io").unwrap().method("StringIO", &[]).unwrap();
    let sys = py.module("sys").unwrap();
    let previous = sys.attr("stderr").unwrap();
    sys.set("stderr", &capture).unwrap();
    let result = py.trace_refresh(&build, &store, || {
        store.method(
            "_finish_unnamed_deploy",
            &[
                &py.text("demo:A")?,
                &py.text("head")?,
                &py.select_page(&none)?,
                &future,
            ],
        )?;
        Ok(())
    });
    sys.set("stderr", &previous).unwrap();
    result.unwrap();
    let log = py
        .decode(&capture.method("getvalue", &[]).unwrap())
        .unwrap();
    assert!(
        log.contains("fixture deploy worker failed") && log.contains("Traceback"),
        "{log}"
    );
}
