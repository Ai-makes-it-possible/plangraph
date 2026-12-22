/* Item details, the responsive sheet, and shared page initialization. */
(function (global) {
  "use strict";

  var PlanUI = (global.PlanUI = global.PlanUI || {});
  var PP = global.PlanPage;
  var PG = global.PlanGraph;
  if (!PP || !PG || typeof document === "undefined") return;

  var state = PP.state;
  var box = PP.$("details");
  var body = null;                                     // cleared per render
  var app = PlanUI.app || null;                        // set by page_boot (fallback below)

  function A() { return app || PlanUI.app; }           // {ui, vm} — vm/ui only (§2)
  function UI() { var a = A(); return a && a.ui; }
  function VM() { var a = A(); return a && a.vm; }
  function noData(msg) { var p = PP.el("p", "sb-empty", msg); return p; }

  /* ---- panel pieces ------------------------------------------------------- */

  function addField(dl, label, value) {
    dl.appendChild(PP.el("dt", null, label));
    dl.appendChild(PP.el("dd", null, value == null || value === "" ? "—" : String(value)));
  }

  /* deps/unblocks as clickable TITLES (§9): label = vm.humanize(key). */
  function addKeys(dl, label, keys) {
    dl.appendChild(PP.el("dt", null, label));
    var dd = PP.el("dd", "keys");
    var V = VM();
    if (!keys || !keys.length) dd.appendChild(PP.el("span", "muted", "none"));
    else keys.forEach(function (k) {
      var known = !!(V && V.items.has(k));
      var b = PP.el("button", "keylink" + (known ? "" : " unknown"),
                    V && known ? V.humanize(k) : k);
      b.type = "button";
      b.title = k;
      if (known) b.addEventListener("click", function () { PP.focusNode(k); });
      else b.disabled = true;
      dd.appendChild(b);
    });
    dl.appendChild(dd);
  }

  function badgeRow(rec) {
    var b = PP.el("div", "badges");
    b.appendChild(PP.el("span", "badge badge-" + (rec.display || "open"), rec.display || rec.state));
    if (rec.kind) b.appendChild(PP.el("span", "badge badge-kind", rec.kind));
    if (rec.operator) b.appendChild(PP.el("span", "badge badge-op", "OPERATOR"));
    if (rec.critical) b.appendChild(PP.el("span", "badge badge-critical", "critical path"));
    else if (rec.unblocks && rec.unblocks.length) b.appendChild(PP.el("span", "badge", "unblocks " + rec.unblocks.length));
    if (rec.loop != null) b.appendChild(PP.el("span", "badge", "loop " + rec.loop));
    return b;
  }

  function evidenceList(rec) {
    if (!rec.evidence || !rec.evidence.length) return noData("No evidence recorded.");
    var ul = PP.el("ul", "evidence");
    rec.evidence.forEach(function (e) {
      var li = PP.el("li");
      li.appendChild(PP.el("span", "ev-kind", e.kind || "?"));
      var ref = e && e.ref && typeof e.ref === "object" ? (e.ref.id || e.ref.sha || e.ref.run_id || JSON.stringify(e.ref)) : e.ref;
      li.appendChild(PP.el("span", "ev-ref", ref || ""));
      if (e.verified) li.appendChild(PP.el("span", "ev-ok", "verified"));
      if (e.at) li.appendChild(PP.el("span", "muted", e.at));
      ul.appendChild(li);
    });
    return ul;
  }

  function actions(rec) {
    var row = PP.el("div", "dp-act");
    var show = PP.el("button", null, "Show in table");
    show.type = "button";
    show.addEventListener("click", function () {
      PlanUI.Pages.show("table");
    });
    var expand = PP.el("button", null, "Expand in graph");
    expand.type = "button";
    expand.addEventListener("click", function () { PP.focusNode(rec.key); });
    var copy = PP.el("button", null, "Copy key");
    copy.type = "button";
    copy.addEventListener("click", function () { copyKey(rec.key, copy); });
    row.appendChild(show); row.appendChild(expand); row.appendChild(copy);
    return row;
  }

  function copyKey(key, btn) {
    var done = function (ok) { btn.textContent = ok ? "Copied" : "Copy failed"; };
    try {
      if (global.navigator && navigator.clipboard && navigator.clipboard.writeText)
        navigator.clipboard.writeText(key).then(function () { done(true); }, function () { done(legacyCopy(key)); });
      else done(legacyCopy(key));
    } catch (e) { done(false); }
  }

  function legacyCopy(text) {                        // offline/artifact-safe path
    try {
      var t = document.createElement("textarea");
      t.value = text;
      t.setAttribute("readonly", "");
      t.style.position = "fixed";
      t.style.opacity = "0";
      document.body.appendChild(t);
      t.select();
      var ok = document.execCommand("copy");
      document.body.removeChild(t);
      return ok;
    } catch (e) { return false; }
  }

  /* ---- render(key): breadcrumb, fields, deps/unblocks, loop, evidence ----- */
  function render(key) {
    if (!body) return;
    PP.clear(body);
    if (!key) { box.hidden = true; return; }
    box.hidden = false;
    var V = VM();
    var rec = V && V.items.get(key);
    if (!rec) {
      var noHead = PP.el("div", "details-head");
      noHead.appendChild(PP.el("h2", null, key));
      body.appendChild(noHead);
      body.appendChild(noData("Not in this snapshot."));
      return;
    }
    body.appendChild(PP.el("p", "dp-crumb",
      [rec.project, rec.phase || "No phase", rec.title || key].filter(Boolean).join(" › ")));

    var head = PP.el("div", "details-head");
    head.appendChild(PP.el("h2", null, key));
    var close = PP.el("button", "details-close", "\u00d7");
    close.type = "button";
    close.setAttribute("aria-label", "Close details");
    close.addEventListener("click", function () { PP.selectNode(null); });
    head.appendChild(close);
    body.appendChild(head);
    body.appendChild(PP.el("p", "details-title", rec.title || key));
    body.appendChild(badgeRow(rec));

    var dl = PP.el("dl", "fields");
    [["project", rec.project], ["phase", rec.phase], ["id", rec.id], ["kind", rec.kind],
     ["state", rec.state], ["display state", rec.display], ["owner", rec.owner],
     ["operator", rec.operator ? "true" : "false"], ["priority", rec.priority],
     ["estimate_h", rec.estimate_h], ["slack_h", rec.slack],
     ["review_tier", rec.reviewTier], ["updated_at", rec.updatedAt]
    ].forEach(function (f) { addField(dl, f[0], f[1]); });
    addKeys(dl, "depends_on", rec.deps);
    addKeys(dl, "unblocks", rec.unblocks);
    if (rec.crossDeps && rec.crossDeps.length) addKeys(dl, "cross-project", rec.crossDeps);
    body.appendChild(dl);

    if (rec.doneCriteria) {
      body.appendChild(PP.el("h3", null, "Done criteria"));
      body.appendChild(PP.el("p", "criteria", rec.doneCriteria));
    }
    if (rec.loop != null) {
      body.appendChild(PP.el("h3", null, "Loop"));
      var loop = PP.el("div", "dp-loop");
      loop.appendChild(PP.el("span", null, "Loop iteration " + rec.loop));
      var linked = (V.decisions || []).filter(function (d) {
        return (d.items || []).indexOf(key) >= 0;
      });
      loop.appendChild(PP.el("span", "dp-k",
        linked.length ? "decisions " + linked.map(function (d) { return d.id; }).join(", ")
                      : "no linked decision"));
      body.appendChild(loop);
    }
    body.appendChild(PP.el("h3", null, "Evidence"));
    body.appendChild(evidenceList(rec));
    var kg = PlanUI.Knowledge && PlanUI.Knowledge.block(key);   // PG-KG-UI: hidden without an export
    if (kg) body.appendChild(kg);
    body.appendChild(actions(rec));
  }

  /* ---- BottomSheet snaps: peek 120 px / half 50 vh / full 92 vh ---------- */
  function snap(dir) {
    var order = ["peek", "half", "full"];
    var i = order.indexOf(box.getAttribute("data-snap"));
    i = Math.max(0, Math.min(order.length - 1, (i < 0 ? 0 : i) + dir));
    box.setAttribute("data-snap", order[i]);
  }

  function bindHandle(h) {
    var startY = null, moved = 0;
    h.addEventListener("pointerdown", function (e) {
      startY = e.clientY; moved = 0;
      try { h.setPointerCapture(e.pointerId); } catch (err) { /* older engine */ }
    });
    h.addEventListener("pointermove", function (e) {
      if (startY === null) return;
      moved = Math.max(moved, Math.abs(e.clientY - startY));
    });
    h.addEventListener("pointerup", function (e) {
      if (startY === null) return;
      var dy = e.clientY - startY;
      startY = null;
      snap(moved < 6 ? 1 : (dy < 0 ? 1 : -1));       // tap cycles, swipe sets
    });
    h.addEventListener("keydown", function (e) {      // keyboard-equivalent drag
      if (e.key === "ArrowUp" || e.key === "Enter" || e.key === " ") { snap(1); e.preventDefault(); }
      else if (e.key === "ArrowDown") { snap(-1); e.preventDefault(); }
    });
  }

  /* mount(): panel chrome once, then follow `ui.sel` (A10 keeps it docked). */
  function mount(ui, vm) {
    app = { ui: ui, vm: vm };
    PP.clear(box);
    var handle = PP.el("button", "dp-handle");
    handle.type = "button";
    handle.setAttribute("aria-label", "Resize details sheet (ArrowUp/ArrowDown)");
    handle.title = "Drag or press arrows to resize";
    bindHandle(handle);
    body = PP.el("div", "dp-body");
    box.appendChild(handle);
    box.appendChild(body);
    var U = UI();
    if (U) U.subscribe(function (keys) {
      if (keys.indexOf("sel") >= 0) {
        state.selected = U.get("sel");               // single reducer for sel
        render(state.selected);
      }
    });
    render(state.selected);
  }

  /* ---- legacy hooks (page_ui.js and the old page call these) -------------- */

  function setTab(name) {
    PP.$("tab-graph").classList.toggle("active", name === "graph");
    PP.$("tab-list").classList.toggle("active", name === "list");
    PP.$("tab-graph").setAttribute("aria-selected", name === "graph" ? "true" : "false");
    PP.$("tab-list").setAttribute("aria-selected", name === "list" ? "true" : "false");
    PP.$("panel-graph").hidden = name !== "graph";
    PP.$("panel-list").hidden = name !== "list";
    if (name === "graph") {
      var ready = function () {
        if (!state.cy) { if (PP.renderGraph) PP.renderGraph(); }
        else { state.cy.resize(); }
      };
      if (typeof global.requestAnimationFrame === "function") global.requestAnimationFrame(ready);
      else setTimeout(ready, 20);
    }
  }

  function bind() {
    if (bind.done) return;
    bind.done = true;
    if (global.matchMedia) {
      var mq = global.matchMedia("(prefers-color-scheme: dark)"), re = function () { PP.renderLegend(); if (state.cy) PP.renderGraph(); };
      if (mq.addEventListener) mq.addEventListener("change", re);
      else if (mq.addListener) mq.addListener(re);
    }
  }

  function initData() {                                // legacy path without boot
    var data = PP.$("snapshot-data");
    if (!data) return false;
    try { state.snapshot = JSON.parse(data.textContent); }
    catch (e) { state.snapshot = { items: [] }; }
    if (!state.snapshot || typeof state.snapshot !== "object") state.snapshot = { items: [] };
    state.items = (state.snapshot.items || []).slice();
    state.projects = PP.uniqueSorted(state.items.map(function (i) { return i.project; }));
    state.tracks = PP.uniqueSorted(state.items.map(function (i) { return i.track; }));
    PP.recompute();
    PP.renderHeader();
    PP.renderChips();
    PP.renderLegend();
    return true;
  }

  function init() {
    if (!state.snapshot) initData();
    bind();
    if (body) render(state.selected);
    if (PP.renderGraph) PP.renderGraph();
    setTab("graph");
  }

  PP.renderDetails = render;        // legacy name kept for page_ui.js callers
  PP.setTab = setTab;
  PP.init = init;
  PP.initData = initData;
  PlanUI.DetailPanel = { mount: mount, render: render, snap: snap };

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})(typeof window !== "undefined" ? window : globalThis);
