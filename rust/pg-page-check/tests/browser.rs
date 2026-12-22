#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Build five projects, with 48 phases arranged in 14 dependency layers.
fn snapshot() -> Value {
    let mut items = Vec::new();
    for phase in 0..48 {
        let layer = phase * 14 / 48;
        for index in 0..22 {
            let mut deps = Vec::new();
            if index == 0 && layer > 0 {
                deps.extend(
                    (0..phase)
                        .filter(|p| p * 14 / 48 + 1 == layer)
                        .map(|p| format!("plangraph:P{p}-0")),
                );
                if layer > 1 {
                    deps.push(format!(
                        "plangraph:P{}-0",
                        (0..phase).find(|p| p * 14 / 48 + 2 == layer).unwrap()
                    ));
                }
            }
            items.push(json!({
                "key": format!("plangraph:P{phase}-{index}"), "title": format!("Task {phase}-{index}"),
                "project": "plangraph", "phase": format!("Phase {phase:02}"), "state": "open", "depends_on": deps
            }));
        }
    }
    for (project, phases) in [
        ("basic-analysis", 4),
        ("field-notes", 2),
        ("solo-project", 1),
        ("sample-project", 3),
    ] {
        for phase in 0..phases {
            items.push(json!({
                "key": format!("{project}:T{phase}"), "title": "Sample task",
                "project": project, "phase": format!("Phase {phase}"), "state": "open",
                "depends_on": ["plangraph:P0-0"]
            }));
        }
    }
    items.push(json!({
        "key": "field-notes:unphased", "title": "Unphased task",
        "project": "field-notes", "state": "open", "depends_on": ["field-notes:T0"]
    }));
    for task in 0..205 {
        items.push(json!({
            "key": format!("basic-analysis:B{task:03}"), "title": format!("Budget task {task}"),
            "project": "basic-analysis", "phase": "Budgeted", "state": if task == 204 { "done" } else { "open" },
            "depends_on": if task == 0 { vec!["basic-analysis:B204"] } else { vec![] }
        }));
    }
    json!({"items": items, "questions": [{
        "id": "Q-1", "project": "field-notes", "item": "field-notes:T0",
        "status": "open", "text": "Review the fixture."
    }]})
}

/// Render the snapshot through the public renderer within the test's command limit.
fn render(scratch: &pg_page_check::Scratch, snapshot: Value) -> PathBuf {
    let snapshot_path = scratch.path().join("snapshot.json");
    let page = scratch.path().join("plan.html");
    fs::write(&snapshot_path, snapshot.to_string()).unwrap();
    let mut python = test_python::command();
    if let Some(root) = env::var_os("PLANGRAPH_PAGE_CHECK_SOURCE").map(PathBuf::from) {
        python
            .current_dir(&root)
            .env("PYTHONPATH", root.join("src"));
    }
    let mut renderer = std::process::Command::new("timeout");
    renderer
        .arg("60")
        .arg(python.get_program())
        .args(python.get_args());
    for (key, value) in python.get_envs() {
        if let Some(value) = value {
            renderer.env(key, value);
        } else {
            renderer.env_remove(key);
        }
    }
    if let Some(dir) = python.get_current_dir() {
        renderer.current_dir(dir);
    }
    let result = renderer
        .args(["-m", "plangraph.render", "--snapshot"])
        .arg(snapshot_path)
        .arg("--out")
        .arg(&page)
        .arg("--cdn")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "renderer failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    page
}

/// Exercise the public renderer and browser at desktop, tablet and phone sizes.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn rendered_graph_fits_open_projects() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let page = render(&scratch, snapshot());
    append_probe(&page, FIXTURE_CONTROLS);
    let browser = pg_page_check::browser(None).unwrap();
    let mut faults = Vec::new();
    for (w, h) in [(1600, 1000), (1024, 768), (390, 844)] {
        faults.extend(
            pg_page_check::check_with_options(
                &page,
                &browser,
                w,
                h,
                &pg_page_check::Options {
                    no_sandbox: env::var_os("PLANGRAPH_BROWSER_NO_SANDBOX").is_some(),
                    timeout: None,
                },
            )
            .unwrap()
            .into_iter()
            .map(|fault| format!("{w}x{h}: {fault}")),
        );
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Install fixture observers after the production scripts.
fn append_probe(page: &Path, script: &str) {
    let html = fs::read_to_string(page).unwrap();
    let mutated = html.replacen("</body>", &format!("<script>{script}</script></body>"), 1);
    assert_ne!(html, mutated);
    fs::write(page, mutated).unwrap();
}

const FIXTURE_CONTROLS: &str = r#"
window.probeFixtureControls = async ({click, key, inside, ready, error, cy, ui, vm}) => {
  const $ = selector => document.querySelector(selector);
  const hash = () => new URLSearchParams(location.hash.slice(1));
  const button = (selector, text) => Array.from(document.querySelectorAll(selector)).find(b => b.textContent === text);
  const back = async () => { history.back(); await new Promise(resolve => setTimeout(resolve, 150)); await ready(); };

  ui.set('sidebar', {...ui.get('sidebar'), tab: 'projects'});
  await click($('#tab-list'));
  $('.tt-grp select').focus();
  await key('ArrowDown');
  if ($('.tt-grp select').value !== 'phase' || hash().get('t_vgroup') !== 'phase') error('table grouping lagged the input');
  await click($('.tg-toggle'));
  if (!hash().has('t_collapsed') || $('.tg-toggle').getAttribute('aria-expanded') !== 'false') error('table group toggle was not saved');
  await click(button('.tt-bar button', 'Collapse all'));
  if (hash().get('t_collapsed')?.split(',').length !== document.querySelectorAll('.tg-toggle').length) error('Collapse all was not saved');
  await click(button('.tt-bar button', 'Expand all'));
  if (hash().has('t_collapsed')) error('Expand all was not saved');

  await click($('#tab-activity'));
  const dates = ['2026-01-05T03:10', '2026-01-06T07:20'];
  document.querySelectorAll('.act-range input').forEach((field, index) => { field.value = dates[index]; });
  await click(button('.act-range button', 'Show'));
  if (Array.from(document.querySelectorAll('.act-range input'), field => field.value).join() !== dates.join() ||
      PlanUI.PageURL.activity().from !== dates[0]) error('Activity custom range was not shown and saved');
  await click($('#tab-needs'));
  const item = vm.items.get('field-notes:T0');
  ui.patch(PlanUI.revealPatch(vm, ui.get(), item.key));
  await ready();
  cy.pan({x: -50000, y: -50000});
  const length = history.length;
  await click($('#ny-row-Q-1 .ny-jump'));
  await ready();
  const task = cy.getElementById('t:' + item.key);
  if (!task.length || !inside(task) || ui.get('sel') !== item.key) error('Jump left the selected task outside the canvas');
  if (history.length !== length + 1) error('Jump created more than one history entry');
  await back();
  if (PlanUI.Pages.current() !== 'needs' || ui.get('sel')) error('one Back did not return from Jump to Needs you');

  $('.tt-age').focus();
  await key('ArrowDown');
  if ($('.tt-age').value !== '1') error('Needs age control did not change');
  await click($('#tab-hosts'));
  await click($('#tab-needs'));
  $('.tt-age').focus();
  await key('ArrowDown');
  if ($('.tt-age').value !== '7') error('Needs age control did not change again');
  await back();
  await back();
  if (ui.get('sidebar').tab !== 'projects' || $('.tt-age').value !== '1') error('Back did not redraw the Needs filters with Projects selected');
  $('.tt-age').focus(); await key('Home');

  PlanUI.Pages.show('graph');
  if (document.body.dataset.sbopen === '0') await click($('#sb-toggle'));
  const project = button('.pt-project-row .pt-title', 'field-notes')?.closest('button');
  if (project?.getAttribute('aria-expanded') === 'false') await click(project);
  const named = $('.pt-eye[aria-label="Hide phase Phase 0 in the graph"]');
  await click(named);
  const phaseState = () => PlanUI.hashDecode(location.hash).filters?.phases;
  if (!phaseState()?.has('') || phaseState().has('Phase 0') ||
      !$('.pt-eye[aria-label="Hide phase No phase in the graph"]')) error('named phase eye did not preserve the No phase label and URL entry');
  const onlyEmpty = PlanUI.hashEncode({filters: {phases: new Set([''])}});
  if (PlanUI.hashDecode(onlyEmpty).filters?.phases.size !== 1 ||
      !PlanUI.hashDecode(onlyEmpty).filters.phases.has('')) error('empty-only phase filter did not round-trip');
  const needsEmpty = PlanUI.NeedsPage.encode({project: ['']});
  if (PlanUI.NeedsPage.decode(needsEmpty).f.project[0] !== '') error('empty Needs project filter did not round-trip');
  await click($('#sb-scrim'));
  await click($('#tab-list'));
  if (!$('#list-content').textContent.includes('Unphased task')) error('the named phase eye hid unphased table items');
  await back();
  if (!phaseState()?.has('') || phaseState().has('Phase 0')) error('Back lost the unnamed phase filter');
  await click($('#sb-toggle'));
  await click($('.pt-eye[aria-label="Show phase Phase 0 in the graph"]'));
  if (!$('#sb-scrim').hidden) await click($('#sb-scrim'));
};
"#;

/// Reject wrong startup selection, unreadable fits and missing dependency ghosts.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn probe_rejects_startup_fit_and_dependency_faults() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let browser = pg_page_check::browser(None).unwrap();
    let options = pg_page_check::Options {
        no_sandbox: env::var_os("PLANGRAPH_BROWSER_NO_SANDBOX").is_some(),
        timeout: None,
    };
    for (mutation, (stage, expected)) in [
        (
            "cy.pan({ x: -100000, y: -100000 });",
            ("start", "children inside canvas"),
        ),
        (
            "cy.viewport({zoom: 0.02, pan: {x: 600, y: 350}});",
            ("start", "children inside canvas"),
        ),
        (
            "cy.nodes('.project-compound').data('project', 'another');",
            ("start", "expected exactly one open project"),
        ),
        (
            "cy.add({data: {id: 'extra', project: 'extra'}, classes: 'project-compound'});",
            ("start", "expected exactly one open project"),
        ),
        (
            "const ghost = cy.getElementById('g:sample:A>peer:C');
             if (!ghost.length || !cy.getElementById('p:peer').length) return false;
             cy.remove(ghost);",
            ("sample|Main", "ghost from peer:C"),
        ),
        (
            "const ghost = cy.getElementById('g:sample:A>upstream:D');
             if (!ghost.length || !cy.getElementById('pc:upstream').length) return false;
             cy.remove(ghost);",
            ("sample|Main", "ghost from upstream:D"),
        ),
    ] {
        let snapshot = json!({"items": [
            {"key":"sample:A", "project":"sample", "phase":"Main", "state":"open", "title":"First", "depends_on":["peer:C","upstream:D"]},
            {"key":"sample:B", "project":"sample", "phase":"Other", "state":"open", "title":"Second"},
            {"key":"peer:C", "project":"peer", "phase":"Peer", "state":"open", "title":"Dependency"},
            {"key":"upstream:D", "project":"upstream", "phase":"Upstream", "state":"open", "title":"Dependency"}
        ]});
        let page = render(&scratch, snapshot);
        let script = format!(
            r#"
const idle = window.__pgLayoutIdle;
window.__pgLayoutIdle = async () => {{
    await idle();
    if (sessionStorage.getItem('mutation-ran')) return;
    const cy = PlanUI.GraphView.getCy();
    if ((() => {{ {mutation} }})() !== false) sessionStorage.setItem('mutation-ran', '1');
}};
"#
        );
        append_probe(&page, &script);
        let faults =
            pg_page_check::check_with_options(&page, &browser, 1600, 1000, &options).unwrap();
        assert!(
            faults
                .iter()
                .any(|fault| fault.starts_with(stage) && fault.contains(expected)),
            "{mutation}: {faults:?}"
        );
    }
}

/// The store alone parses and writes the sharing address.
#[test]
fn address_codec_owned_by_store() {
    let boot = include_str!("../../../src/plangraph/web/page_boot.js");
    let store = include_str!("../../../src/plangraph/web/page_store.js");
    assert!(boot.lines().count() <= 400);
    assert!(store.contains("function hashDecode"));
    assert!(store.contains("function hashEncode"));
    assert!(boot.contains("PlanUI.PageURL.read"));
    for implementation in [
        "function hashDecode",
        "function hashEncode",
        "location.search",
        "history.replaceState",
    ] {
        assert!(
            !boot.contains(implementation),
            "{implementation} belongs in the store"
        );
    }
}

/// The probe can run without Chromium's privileged sandbox on the build host.
#[test]
fn command_accepts_no_sandbox_and_timeout() {
    let result = std::process::Command::new("timeout")
        .args([
            "5",
            env!("CARGO_BIN_EXE_pg-page-check"),
            "--no-sandbox",
            "--timeout-s",
            "1",
        ])
        .output()
        .unwrap();
    let error = String::from_utf8(result.stderr).unwrap();
    assert!(!result.status.success());
    assert!(error.contains("--page FILE"), "{error}");
}

/// Collapsed labels use the graph style's explicit width and line wrapping.
#[test]
fn collapsed_style_wraps_label_to_card_width() {
    let styles = include_str!("../../../src/plangraph/web/page_graph_ext.js");
    let collapsed = styles
        .lines()
        .find(|line| line.contains(r#"selector: "node.phase-collapsed, node.project-collapsed""#))
        .unwrap();
    assert!(collapsed.contains(r#""text-max-width": 10000"#));
    assert!(collapsed.contains(r#"wrapLabel(ele.data("label"), 272,"#));
}

/// Inject the kind of in-place mutations that aliased camera snapshots miss.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn probe_detects_in_place_pan_and_position_changes() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let page = render(
        &scratch,
        json!({"items": [
            {"key": "sample:A", "project": "sample", "state": "open", "title": "A"}
        ]}),
    );
    let html = fs::read_to_string(&page).unwrap();
    let mutated = html.replace(
        "</body>",
        r#"
<script>
const originalDetails = PlanPage.renderDetails;
PlanPage.renderDetails = function (key) {
  originalDetails(key);
  const cy = PlanUI.GraphView.getCy();
  if (key && cy && PlanUI.Pages.current() === "graph") {
    cy.pan().x += 20;
    const node = cy.getElementById("t:" + key);
    if (node.length) node.position().x += 30;
  }
};
</script></body>"#,
    );
    assert_ne!(html, mutated);
    fs::write(&page, mutated).unwrap();
    let faults = pg_page_check::check_with_options(
        &page,
        &pg_page_check::browser(None).unwrap(),
        1600,
        1000,
        &pg_page_check::Options {
            no_sandbox: env::var_os("PLANGRAPH_BROWSER_NO_SANDBOX").is_some(),
            timeout: None,
        },
    )
    .unwrap();
    assert!(
        faults
            .iter()
            .any(|fault| fault == "opening details: camera pan changed"),
        "{faults:?}"
    );
    assert!(
        faults
            .iter()
            .any(|fault| fault == "opening details: graph nodes moved"),
        "{faults:?}"
    );
}
