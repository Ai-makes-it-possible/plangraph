use super::*;

/// The range gate finds sibling-script and package-initializer callers.
#[test]
fn fix2_python_port_finds_local_and_ancestor_package_imports() {
    for (module, caller, source) in [
        (
            "tools/transport.py",
            "tools/client.py",
            "from transport import member",
        ),
        (
            "src/plangraph/nested/__init__.py",
            "src/plangraph/nested/client.py",
            "from . import member",
        ),
        (
            "src/plangraph/nested/__init__.py",
            "src/plangraph/nested/deep/client.py",
            "from .. import member",
        ),
    ] {
        let (tmp, _) = fixture();
        let root = tmp.path();
        for (path, text) in [(module, "member = None"), (caller, source)] {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), format!("{text}\n")).unwrap();
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "add module and caller"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        fs::remove_file(root.join(module)).unwrap();
        let (success, diagnostics) = check(root, &base, &format!("Port\n\nPorted-From: {module}"));
        assert!(
            !success
                && diagnostics.contains(&format!("{caller} still imports ported module {module}")),
            "{diagnostics}"
        );
    }
}
