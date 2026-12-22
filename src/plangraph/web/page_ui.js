/* plangraph page — shared state, controls and the cytoscape graph.
 *
 * Read-only: nothing here mutates the snapshot or sends a request. Pure
 * derivations live in page.js (PlanGraph); the details/list/tab views live in
 * page_details.js and share this file's state through `window.PlanPage`. */
(function (global) {
  "use strict";

  var PG = global.PlanGraph;
  if (!PG || typeof document === "undefined") return;

  var state = {
    snapshot: null,
    items: [],
    byKey: {},
    projects: [],
    tracks: [],
    projectsOff: {},
    tracksOff: {},
    display: {},
    unblocks: {},
    critical: { keys: [], hours: 0 },
    criticalIndex: {},
    ready: [],
    blocked: {},
    inProgress: [],
    selected: null,
    cy: null
  };

  function $(id) {
    return document.getElementById(id);
  }

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function clear(n) {
    while (n.firstChild) n.removeChild(n.firstChild);
  }

  function setText(n, t) {
    n.textContent = t === undefined || t === null ? "" : String(t);
  }

  function cssVar(name) {
    return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  }

  function uniqueSorted(values) {
    var seen = {};
    var out = [];
    values.forEach(function (v) {
      if (v !== undefined && v !== null && !seen[v]) {
        seen[v] = true;
        out.push(v);
      }
    });
    return out.sort();
  }

  function effectivePhase(it) {
    return it.phase || it.track || "";
  }

  function visible(it) {
    return !state.projectsOff[it.project] && !state.tracksOff[effectivePhase(it)];
  }

  function visibleItems() {
    return state.items.filter(visible);
  }

  function recompute() {
    state.byKey = PG.indexByKey(state.items);
    state.display = PG.computeDisplayState(state.items);
    state.unblocks = PG.unblocksMap(state.items);
    state.critical = PG.criticalPath(state.items);
    state.criticalIndex = {};
    state.critical.keys.forEach(function (k, i) {
      state.criticalIndex[k] = i;
    });
    state.ready = PG.readyList(state.items);
    state.blocked = PG.blockedBy(state.items);
    state.inProgress = PG.inProgress(state.items);
  }

  /* ---- header, chips, legend --------------------------------------------- */

  /* page_stamp.js loads after this file (JS_FILES order), so register the
   * 60 s clock-refresh callback on the first render, when Stamp is present. */
  var clockRegistered = false;

  function renderHeader() {
    var n = state.items.length;
    var snap = state.snapshot || {};
    var meta = $("meta-line");
    var suffix = " · " + n + " item" + (n === 1 ? "" : "s");
    var Stamp = global.PlanUI.Stamp;
    if (!clockRegistered) {
      clockRegistered = true;
      Stamp.setRefresh(renderHeader); // V-SHELL-4: start the 60 s re-render clock
    }
    var st = Stamp.format(Stamp.buildSha(), snap.generated, snap.head_seq, snap.head, Date.now());
    setText(meta, st.text + suffix);
    if (st.title) meta.setAttribute("title", st.title);
    else meta.removeAttribute("title");
    var cls = String(meta.className || "").split(/\s+/).filter(function (c) {
      return c && c !== "stamp-stale";
    });
    if (st.stale) cls.push("stamp-stale"); // V-SHELL-4: amber past 15 min
    meta.className = cls.join(" ");
    var pe = Math.round(PG.percentDone(state.items, "estimate") * 100);
    var pc = Math.round(PG.percentDone(state.items, "count") * 100);
    $("progress-bar").style.width = pe + "%";
    setText($("progress-text"), pe + "% done by estimate · " + pc + "% by count");
  }

  function renderLegend() {
    var box = $("legend");
    clear(box);
    box.appendChild(el("span", "legend-title", "Legend"));
    [
      ["state-ready", "ready"],
      ["state-blocked", "blocked"],
      ["state-claimed", "claimed"],
      ["state-in_review", "in review"],
      ["state-done", "done"],
      ["state-cancelled", "cancelled"],
      ["critical", "critical path"],
      ["group", "done (collapsed)"],
      ["wait-answer", "Needs your answer"], ["wait-task", "Needs your task"]   // D-677
    ].forEach(function (pair) {
      var item = el("span", "legend-item");
      var sw = el("span", "swatch");
      sw.style.background = cssVar("--" + pair[0]);
      item.appendChild(sw);
      item.appendChild(el("span", null, pair[1]));
      box.appendChild(item);
    });
  }

  /* ---- graph -------------------------------------------------------------- */

  global.PlanPage = {
    state: state,
    $: $,
    el: el,
    clear: clear,
    setText: setText,
    cssVar: cssVar,
    uniqueSorted: uniqueSorted,
    visible: visible,
    visibleItems: visibleItems,
    recompute: recompute,
    renderHeader: renderHeader,
    /* toggleFilter/isFilterOn/renderChips attach here from page_ui_filters.js. */
    renderLegend: renderLegend
  };
})(typeof window !== "undefined" ? window : globalThis);
