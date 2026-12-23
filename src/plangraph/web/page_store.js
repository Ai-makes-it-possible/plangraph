/* PlanUI store — the `ui` state of UI-PLAN §3 (store row of §2: `page_store.js`
 * → `Store (get/set/patch/subscribe)` → `ui` patches → `change(keys[])`).
 * Pure state container: no DOM, no I/O, ES5-safe, no modules; attaches to the
 * shared `PlanUI` namespace and exports it for node tests.
 *
 * Semantics (T1):
 *   - defaults are a FRESH object every call (new Sets/Map/objects each time,
 *     nothing shared between Store instances), overridden key-for-key by the
 *     constructor argument — partial state still renders with full defaults;
 *   - `patch` / `set` compare strictly (`!==`): an unchanged value is a no-op
 *     and emits nothing;
 *   - one `change(keys[])` event per patch, keys in patch-argument order.
 */
(function (global) {
  "use strict";

  var PlanUI = (global.PlanUI = global.PlanUI || {});

  /* State shared by the views. The URL codec persists shareable fields. */
  function sidebarStartsOpen() {
    return !global.matchMedia || !global.matchMedia("(max-width: 1199px)").matches;
  }

  function freshDefaults() {
    return {
      page: "graph",
      view: "graph",                     // "graph" | "table"
      sel: null,                         // selected key | null (hash param `sel`)
      query: "",
      collapsedPhases: new Set(),        // "proj|phase" ids
      collapsedProjects: new Set(),
      expanded: new Set(),               // task cards open in the graph
      moreShown: {},                     // "proj|phase" -> extra task nodes past the budget (session only)
      filters: { projects: new Set(), phases: new Set(), states: new Set(),
                 owners: new Set(), operatorOnly: false, loopOnly: false,
                 edgeMode: "all" },      // "all" | "critical" | "blocking" | "cross"
      matchMode: "dim",                  // "dim" | "hide" (§7 graph effect)
      revealMatches: false,
      sort: { col: null, dir: "asc" },
      group: "project>phase",            // "project>phase" | "none"
      tableSel: new Set(),
      prioPending: new Map(),            // key -> int, T3 batch panel
      sidebar: { open: sidebarStartsOpen(), tab: "needs" },
      settings: { textSize: "M", theme: "auto", workMode: "batch", showCritical: true,
                  showCross: true, autoCollapseDone: false, animate: true },
      focusProject: null                 // phone: one project in view (A11)
    };
  }

  /* Fresh defaults with a caller override object merged on top (top level
   * only: `filters`/`settings` are replaced wholesale when overridden). */
  function defaultUI(overrides) {
    var ui = freshDefaults();
    Object.keys(overrides || {}).forEach(function (k) { ui[k] = overrides[k]; });
    return ui;
  }

  /* ---- hash codec (§3/R6: `#v=table&sel=…&q=…` + collapse/filter/focus) --
   * Compact: Sets are comma-joined percent-encoded ids; defaults omitted so
   * a fresh page keeps an empty hash. Decode never throws: each bad field
   * is ignored, the rest still applies. */
  function hEnc(v) {
    try { return encodeURIComponent(String(v)); } catch (e) { return ""; }
  }
  function hDec(v) {
    try { return decodeURIComponent(v); } catch (e) { return v; }
  }
  function hDecS(raw) {
    try { return decodeURIComponent(raw); } catch (e) { return null; }
  }
  /** Phase lists preserve empty entries, including an empty-only allow-list. */
  function hEncList(set, allowEmpty) {
    var out = [];
    try {
      if (set && typeof set.forEach === "function") {
        set.forEach(function (v) { if (v != null && (allowEmpty || String(v) !== "")) out.push(hEnc(v)); });
      }
    } catch (e) { /* malformed set: encode what we have */ }
    return out.join(",");
  }
  function hDecList(raw, allowEmpty) {
    var set = new Set();
    try {
      String(raw == null ? "" : raw).split(",").forEach(function (p) {
        if (!p && !allowEmpty) return;
        var d;
        try { d = decodeURIComponent(p); } catch (e) { return; }
        if (d || allowEmpty) set.add(d);
      });
    } catch (e) { return null; }
    return set.size ? set : null;
  }
  /* state-like → "#…", defaults omitted */
  function hashEncode(st, vm) {
    if (!st) return "";
    var p = [];
    try {
      if (vm) p.push("gc=3");
      else if (st.graphStateVersion) p.push("gc=2");
      if (st.page && (vm || (st.page !== "graph" && st.page !== "table"))) p.push("pg=" + hEnc(st.page));
      if (st.view === "table") p.push("v=table");
      if (st.sel) p.push("sel=" + hEnc(st.sel));
      if (st.query) p.push("q=" + hEnc(st.query));
      var sb = st.sidebar || {};
      if (sb.tab && sb.tab !== "needs") p.push("sb=" + hEnc(sb.tab));
      if (typeof sb.open === "boolean" && sb.open !== sidebarStartsOpen()) p.push("so=" + (sb.open ? "1" : "0"));
      if (vm) {
        var open = [], phases = [];
        vm.projects.forEach(function (project) {
          if (!st.collapsedProjects.has(project.name)) open.push(project.name);
          project.phases.forEach(function (phase) {
            var id = project.name + "|" + phase.name;
            if (!st.collapsedPhases.has(id)) phases.push(id);
          });
        });
        if (open.length) p.push("op=" + hEncList(open));
        if (phases.length) p.push("oph=" + hEncList(phases));
      } else {
        var cp = hEncList(st.collapsedPhases), cr = hEncList(st.collapsedProjects);
        if (cp || st.graphStateVersion) p.push("cph=" + cp);
        if (cr) p.push("cpr=" + cr);
      }
      var ex = hEncList(st.expanded);
      if (ex) p.push("ex=" + ex);
      if (st.focusProject) p.push("fp=" + hEnc(st.focusProject));
      var f = st.filters || {};
      var fpr = hEncList(f.projects);
      if (fpr) p.push("fpr=" + fpr);
      if (f.phases && f.phases.size) p.push("fph=" + hEncList(f.phases, true));
      var states = hEncList(f.states), owners = hEncList(f.owners);
      if (states) p.push("fst=" + states);
      if (owners) p.push("fow=" + owners);
      if (f.operatorOnly) p.push("fop=1");
      if (f.loopOnly) p.push("fl=1");
      if (f.edgeMode === "critical" || f.edgeMode === "blocking" || f.edgeMode === "cross") {
        p.push("em=" + hEnc(f.edgeMode));
      }
      if (st.matchMode === "hide") p.push("mm=hide");
    } catch (e) { /* never throws: return what we have */ }
    return p.length ? "#" + p.join("&") : "";
  }
  /* "#…" → partial patch object; malformed input never throws (R6) */
  function hashDecode(str) {
    var out = {};
    var s = String(str == null ? "" : str).replace(/^#/, "");
    if (!s) return out;
    var filters = freshDefaults().filters, hasFilters = false, explicitEmptyPhases = false;
    s.split("&").forEach(function (pair) {
      try {
        var i = pair.indexOf("=");
        if (i < 1) return;
        var k = pair.slice(0, i), raw = pair.slice(i + 1), v = hDec(raw);
        if (k === "v") out.view = v === "table" ? "table" : "graph";
        else if (k === "gc" && (v === "2" || v === "3")) out.graphStateVersion = Number(v);
        else if (k === "pg") out.page = v;
        else if (k === "op") out.openProjects = hDecList(raw);
        else if (k === "oph") out.openPhases = hDecList(raw);
        else if (k === "sel") { var s1 = hDecS(raw); if (s1) out.sel = s1; }
        else if (k === "q") { var q1 = hDecS(raw); if (q1) out.query = q1; }
        else if (k === "sb") { var t1 = hDecS(raw); if (t1) out.tab = t1; }
        else if (k === "so") out.open = v !== "0";
        else if (k === "cph") { var a = hDecList(raw); if (a) out.collapsedPhases = a; else if (!raw) explicitEmptyPhases = true; }
        else if (k === "cpr") { var b = hDecList(raw); if (b) out.collapsedProjects = b; }
        else if (k === "ex") { var c = hDecList(raw); if (c) out.expanded = c; }
        else if (k === "fp") { var f1 = hDecS(raw); if (f1) out.focusProject = f1; }
        else if (["fpr", "fph", "fst", "fow"].indexOf(k) >= 0) {
          var field = { fpr: "projects", fph: "phases", fst: "states", fow: "owners" }[k];
          filters[field] = hDecList(raw, k === "fph") || new Set(); hasFilters = true;
        }
        else if (k === "fop") { filters.operatorOnly = v === "1"; hasFilters = true; }
        else if (k === "fl") { filters.loopOnly = v === "1"; hasFilters = true; }
        else if (k === "em" && ["critical", "blocking", "cross"].indexOf(v) >= 0) {
          filters.edgeMode = v; hasFilters = true;
        }
        else if (k === "mm") { if (v === "hide" || v === "dim") out.matchMode = v; }
      } catch (e) { /* one bad field never breaks the rest */ }
    });
    if (explicitEmptyPhases && out.graphStateVersion === 2) out.collapsedPhases = new Set();
    if (hasFilters) out.filters = filters;
    return out;
  }
  var PAGE_NAMES = ["graph", "table", "needs", "activity", "progress", "hosts", "agents", "knowledge", "settings"];
  var coreKeys = /^(?:v|gc|pg|sel|q|sb|so|cph|cpr|op|oph|ex|fp|fpr|fph|fst|fow|fop|fl|em|mm)=/;
  var extras = {}, urlUI, urlVM, restoring = false, queryRemainder = "", currentAddress = "";

  /** Read legacy query fields first and let the canonical hash override them. */
  function readAddress(vm) {
    var loc = global.location || {};
    var search = (loc.search || "").slice(1).split("&").filter(Boolean);
    var hash = (loc.hash || "").slice(1).split("&").filter(Boolean);
    var merged = new Map();
    search.concat(hash).forEach(function (part) { merged.set(part.split("=")[0], part); });
    var parts = Array.from(merged.values());
    ["t", "n", "a"].forEach(function (kind) {
      extras[kind] = parts.filter(function (part) { return part.indexOf(kind + "_") === 0; }).join("&");
    });
    queryRemainder = search.filter(function (part) { return !coreKeys.test(part) && !/^[tna]_/.test(part); }).join("&");
    var state = hashDecode(parts.join("&"));
    var def = freshDefaults();
    if (state.graphStateVersion === 3) {
      var overview = PlanUI.overviewState(vm, { level: "project" });
      (state.openProjects || []).forEach(function (name) { overview.collapsedProjects.delete(name); });
      (state.openPhases || []).forEach(function (name) { overview.collapsedPhases.delete(name); });
      Object.assign(state, overview);
    }
    var page = state.page === "qa" ? "needs" : state.page;
    if (PAGE_NAMES.indexOf(page) < 0) page = state.view || def.view;
    if (!state.page && !state.view && extras.n) page = "needs";
    else if (!state.page && !state.view && extras.t) page = "table";
    var clusters = PlanUI.startingClusters(vm, state);
    var selected = vm.items.get(state.sel);
    var reveal = selected && PlanUI.revealPatch(vm, clusters, selected.key);
    if (selected && state.focusProject && state.focusProject !== selected.project) {
      state.focusProject = selected.project;
    }
    return Object.assign(clusters, reveal, {
      page: page, view: page === "graph" || page === "table" ? page : (state.view || def.view),
      sel: state.sel || null,
      query: state.query || (extras.t && PlanUI.tableUrlDecode ? PlanUI.tableUrlDecode(extras.t).search : ""), expanded: state.expanded || def.expanded,
      filters: state.filters || def.filters, focusProject: state.focusProject || null,
      matchMode: state.matchMode || def.matchMode,
      sidebar: { open: state.open === undefined ? def.sidebar.open : state.open,
        tab: ["projects", "needs", "qa", "answers", "settings"].indexOf(state.tab) >= 0 ? state.tab : def.sidebar.tab }
    });
  }

  /** Build one shareable address with state from the three view codecs. */
  function address(state, parts) {
    var hash = hashEncode(state, urlVM);
    var extra = [parts.t, parts.n, parts.a].filter(Boolean).join("&");
    if (extra) hash += (hash ? "&" : "#") + extra;
    return global.location.pathname + (queryRemainder ? "?" + queryRemainder : "") + hash;
  }

  /** Only a changed page or selection creates a same-document history entry. */
  function writeAddress(push) {
    if (!urlUI || restoring || !global.history || !global.location) return;
    var next = address(urlUI.get(), extras), loc = global.location;
    if (next === loc.pathname + loc.search + loc.hash) return;
    try { global.history[push ? "pushState" : "replaceState"](null, "", next); }
    catch (e) { global.console.warn("Could not update the plan page address."); }
    currentAddress = loc.href;
  }

  /** Restore both browser traversal and externally changed fragments without echoing them. */
  function mountAddress(ui, vm, restore) {
    urlUI = ui; urlVM = vm;
    ui.subscribe(function (keys) {
      writeAddress(keys.indexOf("page") >= 0 || keys.indexOf("sel") >= 0);
    });
    function visit() {
      if (currentAddress === global.location.href) return;
      currentAddress = global.location.href;
      restoring = true;
      try { restore(readAddress(vm)); } finally { restoring = false; }
    }
    if (global.addEventListener) {
      global.addEventListener("popstate", visit);
      global.addEventListener("hashchange", visit);
    }
    currentAddress = global.location && global.location.href;
  }

  PlanUI.PageURL = {
    read: readAddress, mount: mountAddress, replace: function () { writeAddress(false); },
    get: function (kind) { return extras[kind] || ""; },
    set: function (kind, value, mode) {
      extras[kind] = value;
      if (mode !== "defer") writeAddress(mode === "push");
    },
    activity: function (mode, from, to) {
      if (mode) {
        extras.a = "a_range=" + hEnc(mode) + (from ? "&a_start=" + hEnc(from) : "") +
          (to ? "&a_end=" + hEnc(to) : "");
        writeAddress(false);
      }
      var params = new URLSearchParams(extras.a || "");
      return { mode: params.get("a_range") || params.get("a_mode") || "24h",
        from: params.get("a_start") || "", to: params.get("a_end") || "" };
    },
    needsLink: function (value, key) {
      return urlUI && global.location
        ? address(Object.assign(urlUI.get(), { page: "needs", sel: key || null }), Object.assign({}, extras, { n: value }))
        : "#pg=needs&" + value;
    }
  };

  PlanUI.hashEncode = hashEncode;
  PlanUI.hashDecode = hashDecode;

  function Store(initial) {
    this._ui = defaultUI(initial);
    this._subs = [];
  }

  /* get() → snapshot copy of the whole ui; get(key) → one value. */
  Store.prototype.get = function (key) {
    if (key !== undefined) return this._ui[key];
    var out = {}, self = this;
    Object.keys(this._ui).forEach(function (k) { out[k] = self._ui[k]; });
    return out;
  };

  /* One `change(keys[])` event per call, keys in patch-key order, empty → none. */
  Store.prototype.patch = function (obj) {
    var changed = [], self = this;
    Object.keys(obj).forEach(function (k) {
      if (self._ui[k] !== obj[k]) {     // strict: unchanged value = no-op
        self._ui[k] = obj[k];
        changed.push(k);
      }
    });
    if (changed.length) this._emit(changed);
    return changed.length > 0;
  };

  Store.prototype.set = function (key, value) {
    var o = {};
    o[key] = value;
    return this.patch(o);
  };

  Store.prototype.subscribe = function (fn) {
    this._subs.push(fn);
    var self = this;
    return function unsubscribe() {     // idempotent
      var i = self._subs.indexOf(fn);
      if (i >= 0) self._subs.splice(i, 1);   // safe during an emit walk
    };
  };

  Store.prototype._emit = function (keys) {
    var payload = keys.slice();
    this._subs.slice().forEach(function (fn) { fn(payload); });
  };

  PlanUI.Store = Store;
  PlanUI.defaultUI = defaultUI;
  PlanUI.freshDefaults = freshDefaults;

  if (typeof module !== "undefined" && module.exports) module.exports = PlanUI;
})(typeof window !== "undefined" ? window : globalThis);
