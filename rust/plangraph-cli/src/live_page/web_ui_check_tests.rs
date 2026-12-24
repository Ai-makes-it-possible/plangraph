use super::*;
use crate::live_page::web::tests::host::jail_starts;
use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use regex::Regex;
use std::{net::TcpListener, os::unix::fs::symlink};

/// Stands for npm and node: notes each call, whether it has the network and may write the
/// browser folder, and anything it can do that it must not.
const SAY: &str = r#"#!/bin/sh
test "$1" = --version && exit 0
calls="$npm_config_cache/calls"
net=offline
bash -c "exec 3<>/dev/tcp/127.0.0.1/$(cat port)" 2>/dev/null && net=online
may=read
touch "$PLAYWRIGHT_BROWSERS_PATH/mark" 2>/dev/null && may=write
test -r ../expected/replies.json || echo "cannot read the checkout" >> "$calls"
touch ../planted 2>/dev/null && echo "wrote the checkout" >> "$calls"
test -e "$(cat hidden)" && echo "sees the folder of the checkout" >> "$calls"
test -e uncommitted && echo "sees a file that is not committed" >> "$calls"
echo "$(basename "$0") $* $net $may" >> "$calls"
test -f fail && test "$1" = test && exit 1
for arg; do
    case $arg in --outputFile=*) test -s unit.json && cp unit.json "${arg#--outputFile=}" ;; esac
done
case "$*" in *test:browser*)
    shard=null
    for arg; do
        case $arg in --shard=*) at=${arg#--shard=} shard="{\"current\":${at%/*},\"total\":${at#*/}}" ;; esac
    done
    test -s browser.json && sed "s|@SHARD@|$shard|" browser.json > "$PLAYWRIGHT_JSON_OUTPUT_FILE"
    test -s link && ln -s "$(realpath linked.json)" "$PLAYWRIGHT_JSON_OUTPUT_FILE" ;;
esac
exit 0
"#;

/// The reports of a unit and a browser run that ran tests, as vitest and Playwright write them.
const UNIT: &str = r#"{"numPassedTests":3,"numFailedTests":0,"numPendingTests":1}"#;
const SOME: &str =
    r#"{"config":{"shard":@SHARD@},"stats":{"expected":2,"skipped":1,"unexpected":0,"flaky":0}}"#;

struct Site {
    root: tempfile::TempDir,
    place: Place,
    _listener: TcpListener,
}

impl Site {
    /// A committed checkout with an interface, a fake node installation and no work yet. A file
    /// of `extra` replaces the usual one of its name.
    fn new(extra: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let repo = path.join("repo");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let hidden = repo.display().to_string();
        let files = [
            ("ui/package-lock.json", "{}"),
            ("ui/port", &port),
            ("ui/hidden", &hidden),
            ("expected/replies.json", "{}"),
            ("ui/unit.json", UNIT),
            ("ui/browser.json", SOME),
        ];
        for (name, content) in files.into_iter().chain(extra.iter().copied()) {
            let file = repo.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        for args in [
            &["init", "--quiet"][..],
            &["add", "--all"],
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=f@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let status = git_test_support::command(&repo)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        }
        fs::write(repo.join("ui/uncommitted"), "").unwrap();
        let node = path.join("node");
        let npm = node.join("lib/node_modules/npm/bin/npm-cli.js");
        fs::create_dir_all(npm.parent().unwrap()).unwrap();
        fs::create_dir_all(node.join("bin")).unwrap();
        write_executable(npm, SAY);
        write_executable(node.join("bin/node"), SAY);
        symlink(
            "../lib/node_modules/npm/bin/npm-cli.js",
            node.join("bin/npm"),
        )
        .unwrap();
        let place = Place {
            repo,
            work: path.join("work"),
            browsers: path.join("browsers"),
            path: format!("{}:/usr/bin:/bin", node.join("bin").display()).into(),
            bwrap: BWRAP.into(),
            private: vec![path.join("home")],
        };
        Self {
            root,
            place,
            _listener: listener,
        }
    }

    fn check(&self, args: &[&str]) -> Result<(), String> {
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        check(&request(&args).unwrap(), &self.place)
    }

    /// What npm and node noted since the last look.
    fn calls(&self) -> Vec<String> {
        let file = self.root.path().join("work/packages/calls");
        let calls = fs::read_to_string(&file).unwrap_or_default();
        let _ = fs::remove_file(file);
        // The report's folder has a name of its own on every run.
        let report = Regex::new(r"--outputFile=\S+").unwrap();
        calls
            .lines()
            .map(|line| report.replace(line, "--outputFile=REPORT").into_owned())
            .collect()
    }
}

const INSTALL: &str = "npm-cli.js ci --ignore-scripts online read";
const BROWSER: &str = "node node_modules/@playwright/test/cli.js install chromium online write";
const CHECKS: [&str; 3] = [
    "npm-cli.js run typecheck offline read",
    "npm-cli.js test -- --reporter=default --reporter=json --outputFile=REPORT offline read",
    "npm-cli.js run build offline read",
];
const BROWSER_TESTS: &str = "npm-cli.js run test:browser -- --reporter=list,json";

#[test]
fn every_command_runs_in_the_jail_and_only_the_downloads_have_the_network() {
    if !jail_starts() {
        return;
    }
    let site = Site::new(&[]);
    assert_eq!(site.check(&[]), Ok(()));
    let tests = format!("{BROWSER_TESTS} offline read");
    let expected = [&[INSTALL, BROWSER][..], &CHECKS, &[&tests]].concat();
    assert_eq!(site.calls(), expected);
}

#[test]
fn the_steps_share_the_work_folder_and_later_slices_run_browser_tests_only() {
    if !jail_starts() {
        return;
    }
    let site = Site::new(&[]);
    let early = site.check(&["test"]).unwrap_err();
    assert!(early.contains("the install step first"), "{early}");
    assert_eq!(site.check(&["install"]), Ok(()));
    assert_eq!(site.check(&["browser"]), Ok(()));
    assert_eq!(site.calls(), [INSTALL, BROWSER]);
    assert_eq!(site.check(&["test", "--shard", "2/3"]), Ok(()));
    let second = format!("{BROWSER_TESTS} --shard=2/3 offline read");
    assert_eq!(site.calls(), [second]);
    assert_eq!(site.check(&["test", "--shard", "1/3"]), Ok(()));
    let first = format!("{BROWSER_TESTS} --shard=1/3 offline read");
    assert_eq!(site.calls(), [&CHECKS[..], &[&first]].concat());
}

/// A test command that ends well is not believed: its report must count a test that ran.
#[test]
fn a_test_command_that_ends_well_without_a_counted_test_is_red() {
    if !jail_starts() {
        return;
    }
    let none = r#"{"numPassedTests":0,"numFailedTests":0,"numPendingTests":0}"#;
    let skipped = r#"{"numPassedTests":0,"numFailedTests":0,"numPendingTests":7}"#;
    let idle = r#"{"config":{"shard":@SHARD@},"stats":{"expected":0,"skipped":0,"unexpected":0,"flaky":0}}"#;
    let left = r#"{"config":{"shard":@SHARD@},"stats":{"expected":0,"skipped":9,"unexpected":0,"flaky":0}}"#;
    for (file, report, slice, expected) in [
        ("ui/unit.json", "", "1/2", "unit tests: no report"),
        ("ui/unit.json", none, "1/2", "unit tests: no test ran"),
        ("ui/unit.json", skipped, "1/2", "unit tests: no test ran"),
        (
            "ui/unit.json",
            "done",
            "1/2",
            "unit tests: the report cannot be read",
        ),
        (
            "ui/unit.json",
            "{}",
            "1/2",
            "unit tests: the report cannot be read",
        ),
        ("ui/browser.json", "", "2/2", "browser tests: no report"),
        ("ui/browser.json", idle, "1/2", "browser tests: no test ran"),
        ("ui/browser.json", left, "2/2", "browser tests: no test ran"),
        (
            "ui/browser.json",
            UNIT,
            "2/2",
            "browser tests: the report cannot be read",
        ),
    ] {
        let site = Site::new(&[(file, report)]);
        assert_eq!(site.check(&["install"]), Ok(()));
        let reason = site.check(&["test", "--shard", slice]).unwrap_err();
        assert!(reason.starts_with(expected), "{file} {report}: {reason}");
    }
}

#[test]
fn a_browser_report_counts_only_for_the_slice_that_was_asked() {
    if !jail_starts() {
        return;
    }
    for shard in [
        r#""shard":{"current":1,"total":2}"#,
        r#""shard":{"current":2,"total":3}"#,
        r#""shard":null"#,
        r#""workers":1"#,
    ] {
        let stats = r#""stats":{"expected":2,"skipped":0,"unexpected":0,"flaky":0}"#;
        let report = format!(r#"{{"config":{{{shard}}},{stats}}}"#);
        let site = Site::new(&[("ui/browser.json", &report)]);
        assert_eq!(site.check(&["install"]), Ok(()));
        let reason = site.check(&["test", "--shard", "2/2"]).unwrap_err();
        let expected = "browser tests: the report is not of slice 2/2";
        assert_eq!(reason, expected, "{report}");
    }
}

#[test]
fn a_report_counts_only_as_a_file_that_this_run_wrote() {
    if !jail_starts() {
        return;
    }
    // The link leads to a report that would count, so only the refusal of links makes it red.
    let valid = SOME.replace("@SHARD@", r#"{"current":2,"total":2}"#);
    let linked = Site::new(&[
        ("ui/browser.json", ""),
        ("ui/linked.json", &valid),
        ("ui/link", "yes"),
    ]);
    assert_eq!(linked.check(&["install"]), Ok(()));
    let reason = linked.check(&["test", "--shard", "2/2"]).unwrap_err();
    assert!(
        reason.starts_with("browser tests: the report cannot be read"),
        "{reason}"
    );

    let site = Site::new(&[]);
    assert_eq!(site.check(&["install"]), Ok(()));
    assert_eq!(site.check(&["test"]), Ok(()));
    fs::remove_file(site.place.work.join("tree/ui/unit.json")).unwrap();
    let reason = site.check(&["test"]).unwrap_err();
    assert!(reason.starts_with("unit tests: no report"), "{reason}");
}

#[test]
fn a_failed_command_ends_the_check_and_is_named() {
    if !jail_starts() {
        return;
    }
    let site = Site::new(&[("ui/fail", "")]);
    let reason = site.check(&[]).unwrap_err();
    assert!(reason.starts_with("npm test -- "), "{reason}");
    assert!(reason.contains(" failed (exit status: 1)"), "{reason}");
    assert_eq!(site.calls().last().map(String::as_str), Some(CHECKS[1]));
}

#[test]
fn without_a_working_jail_nothing_of_the_interface_runs() {
    let mut site = Site::new(&[]);
    let broken = site.root.path().join("broken-bwrap");
    let script = "#!/bin/sh\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n";
    write_executable(broken.clone(), script);
    for (bwrap, expected) in [
        (broken, "setting up uid map"),
        (site.root.path().join("no-bwrap"), "is not installed"),
    ] {
        site.place.bwrap = bwrap;
        let reason = site.check(&[]).unwrap_err();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(site.calls(), Vec::<String>::new());
    }
}

#[test]
fn the_command_takes_one_step_and_a_slice_of_its_tests() {
    let ask = |args: &[&str]| {
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        request(&args)
    };
    let all = vec![Step::Install, Step::Browser, Step::Test];
    assert_eq!(
        ask(&[]),
        Ok(Request {
            steps: all,
            shard: None
        })
    );
    assert_eq!(
        ask(&["test", "--shard", "3/3"]),
        Ok(Request {
            steps: vec![Step::Test],
            shard: Some((3, 3))
        })
    );
    for bad in [
        &["deploy"][..],
        &["install", "test"],
        &["--shard"],
        &["--shard", "0/3"],
        &["--shard", "4/3"],
        &["--shard", "one/3"],
    ] {
        assert_eq!(ask(bad), Err(USAGE.to_owned()), "{bad:?}");
    }
}
