//! Browser-side observations through the page's real store and tap handlers.

pub const SCRIPT: &str = r#"
(() => {
  const faults = [];
  const error = message => faults.push(String(message));
  window.addEventListener('error', event => error(event.message || 'script failed to load'));
  window.addEventListener('unhandledrejection', event => error(event.reason));
  const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
  const send = async (path, value) => {
    const response = await fetch(path, {method: 'POST', body: JSON.stringify(value)});
    if (!response.ok) throw new Error('probe server refused ' + path);
  };
  const step = (label, projects) => send('progress', {label, projects});
  const click = async element => {
    if (!element) throw new Error('browser click target missing');
    element.scrollIntoView({block: 'nearest', inline: 'nearest'});
    const {x, y, width, height} = element.getBoundingClientRect();
    if (!width || !height) throw new Error('browser click target hidden');
    await send('input', {kind: 'click', x: x + width / 2, y: y + height / 2});
  };
  const key = key => send('input', {kind: 'key', key});
  const copyPoint = ({x, y}) => ({x, y});
  const drift = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);
  const pending = 'pg-page-check-resume';
  const resume = (kind, rest, hash) => {
    sessionStorage.setItem(pending, JSON.stringify({kind, ...rest, faults}));
    if (hash !== undefined) history.replaceState(null, '', hash);
    location.reload();
  };

  window.addEventListener('load', async () => {
    try {
      const {ui, vm} = PlanUI.app;
      const stored = JSON.parse(sessionStorage.getItem(pending));
      sessionStorage.removeItem(pending);
      if (stored) faults.unshift(...stored.faults);
      await step(stored ? stored.kind : 'waiting for initial layout', vm.projects.length);
      if (window.innerWidth !== probeSize[0] || window.innerHeight !== probeSize[1]) {
        error('requested viewport ' + probeSize.join('×') + ', got ' + innerWidth + '×' + innerHeight);
      }
      const ready = async () => {
        await window.__pgLayoutIdle();
        await delay(280);
        if (document.querySelector('#graph-engine-banner:not([hidden])')) {
          throw new Error('graph engine reported a layout failure');
        }
      };
      await ready();
      const cy = PlanUI.GraphView.getCy();
      const box = node => node.renderedBoundingBox({includeLabels: false, includeOverlays: false});
      const inside = (node, readable = false) => {
        const inset = PlanUI.sheetInset(), b = box(node);
        // Dense overviews can fit small cards. A focused task also needs readable text.
        return node.visible() && b.w >= 8 && b.h >= 2 &&
          (!readable || (parseFloat(node.style('font-size')) * cy.zoom() >= 8 && parseFloat(node.style('text-opacity')) > 0)) &&
          b.x1 >= inset.left - 2 && b.y1 >= inset.top - 2 &&
          b.x2 <= cy.width() - inset.right + 2 && b.y2 <= cy.height() - inset.bottom + 2;
      };
      const waitForGraph = async (expected, label) => {
        const deadline = performance.now() + 4000;
        // A tap can return before the debounced rebuild creates its replacement box.
        while (!expected()) {
          if (performance.now() >= deadline) return false;
          await delay(16);
        }
        let timer;
        try {
          await Promise.race([ready(), new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error(label + ': graph did not become idle after tap')),
              Math.max(0, deadline - performance.now()));
          })]);
        } finally {
          clearTimeout(timer);
        }
        return true;
      };
      const tap = async (node, expected, point = copyPoint(node.renderedPosition())) => {
        // The project switch check may start with the card outside the current viewport.
        const inset = PlanUI.sheetInset(), width = cy.width(), height = cy.height() - inset.bottom;
        if (point.x < 3 || point.x > width - 3 || point.y < 3 || point.y > height - 3) {
          cy.panBy({x: width / 2 - point.x, y: height / 2 - point.y});
          point = {x: width / 2, y: height / 2};
          await new Promise(resolve => requestAnimationFrame(resolve));
        }
        const canvas = cy.container().getBoundingClientRect();
        await send('input', {kind: 'click', x: canvas.left + point.x, y: canvas.top + point.y});
        return await waitForGraph(expected, node.id()) ? point : null;
      };
      const stable = async task => {
        const take = () => ({zoom: cy.zoom(), pan: copyPoint(cy.pan()),
          positions: new Map(cy.nodes().map(node => [node.id(), copyPoint(node.position())]))});
        const check = (before, label, reveal = false) => {
          if (!reveal && drift(before.pan, cy.pan()) > 1) error(label + ': camera pan changed');
          if (Math.abs(cy.zoom() - before.zoom) > 0.0005) error(label + ': camera zoom changed');
          if (cy.nodes().length !== before.positions.size || cy.nodes().some(node => {
            const p = before.positions.get(node.id());
            return !p || drift(p, node.position()) > 0.01;
          })) error(label + ': graph nodes moved');
        };
        const before = take();
        const original = box(task);
        const taskKey = task.data('key');
        const detailsOpen = () => ui.get('sel') === taskKey && !document.getElementById('details').hidden;
        if (!await tap(task, detailsOpen) || !detailsOpen()) {
          error('task tap did not open details for ' + taskKey);
          return;
        }
        const clippedByDock = probeSize[0] > 700 && probeSize[0] < 1200 &&
          (original.x1 < 24 || original.x2 > cy.width() - 24 ||
           original.y1 < 24 || original.y2 > cy.height() - 24);
        check(before, 'opening details', clippedByDock);
        if (clippedByDock && !inside(task)) error('opening details: dock obscured the task');
        cy.panBy({x: 15, y: 22});
        const panned = take();
        await click(document.querySelector('.details-close'));
        const resize = width => send('input', {kind: 'resize', width, height: probeSize[1]});
        try {
          await resize(probeSize[0] - 32);
          await ready();
          check(panned, 'closing details and resizing');
        } finally {
          await resize(probeSize[0]);
        }
        await ready();
      };
      const inspect = (node, label) => {
        if (!node.length) { error(label + ': open box missing'); return; }
        const children = node.children();
        const count = children.filter(child => inside(child)).length;
        if (!children.length || count < children.length * 0.9) {
          error(label + ': ' + count + '/' + children.length + ' children inside canvas');
        }
        const descendants = new Set(node.descendants().map(child => child.id()));
        const visible = new Set(cy.nodes().filter(child => inside(child)).map(child => child.id()));
        const representation = (item, source) =>
          [source && item.loop && 'x:' + item.key, 't:' + item.key,
           'phc:' + item.project + '|' + item.phase, 'pc:' + item.project].find(id => id && visible.has(id));
        const arrows = new Set(cy.edges().filter(edge => edge.visible())
          .map(edge => edge.source().id() + '->' + edge.target().id()));
        const settings = ui.get('settings');
        for (const item of vm.items.values()) {
          const to = representation(item, false);
          if (!to) continue;
          for (const key of item.deps) {
            const dep = vm.items.get(key);
            if (!dep) continue;
            const cross = dep.project !== item.project;
            if (cross ? settings.showCross === false :
                !settings.showAllEdges && dep.state === 'done' && item.state === 'done') continue;
            const from = cross ? 'g:' + item.key + '>' + key : representation(dep, true);
            if (cross && to === 't:' + item.key && descendants.has(to) &&
                !cy.getElementById(from).length &&
                (cy.getElementById('p:' + dep.project).visible() ||
                 cy.getElementById('pc:' + dep.project).visible())) {
              error(label + ': missing cross-project ghost from ' + key + ' to ' + to);
              return;
            }
            // A cross-project arrow starts at its visible ghost in the consumer phase.
            if (from && visible.has(from) && from !== to &&
                (descendants.has(from) || descendants.has(to)) && !arrows.has(from + '->' + to)) {
              error(label + ': missing drawable dependency from ' + from + ' to ' + to);
              return;
            }
          }
        }
      };
      const close = async (node, id, label) => {
        const b = box(node);
        const zoom = cy.zoom();
        const header = {x: (b.x1 + b.x2) / 2, y: b.y1 + 22 * zoom};
        const closedBox = () => cy.getElementById(id);
        const point = await tap(node, () => closedBox().length, header);
        const closed = closedBox();
        if (!point || !closed.length) { error(label + ': closed box ' + id + ' never appeared'); return; }
        const distance = drift(closed.renderedPosition(), point);
        if (distance > 4) error(label + ': close moved the header by ' + distance.toFixed(2) + ' px');
        if (cy.zoom() !== zoom) error(label + ': close changed zoom from ' + zoom + ' to ' + cy.zoom());
      };
      const taskInView = (key, label) => {
        const task = cy.getElementById('t:' + key);
        if (ui.get('sel') !== key || !task.length || !inside(task, true)) {
          error(label + ': did not restore selected task in the canvas');
        }
        const item = vm.items.get(key);
        if (item && item.phase === '' && !document.querySelector('.dp-crumb')?.textContent.includes('No phase')) {
          error(label + ': missing No phase breadcrumb');
        }
      };

      if (stored?.kind === 'restoring selection') {
        taskInView(stored.key, 'reload');
        resume('opening selection-only link', {key: stored.other}, '#sel=' + encodeURIComponent(stored.other));
        return;
      }
      if (stored?.kind === 'opening selection-only link') {
        taskInView(stored.key, 'selection-only link');
        const open = cy.nodes('.project-compound');
        if (open.length !== 1 || open[0].data('project') !== vm.items.get(stored.key).project) {
          error('selection-only link: start opened a different project');
        }
        resume('opening table selection link', {key: stored.key}, '#v=table&sel=' + encodeURIComponent(stored.key));
        return;
      }
      if (stored?.kind === 'opening table selection link') {
        if (PlanUI.Pages.current() !== 'table') error('selection link did not open the table');
        PlanUI.Pages.show('graph');
        await ready();
        taskInView(stored.key, 'table selection link');
        await send('result', faults);
        return;
      }
      if (!stored) {
        if (probeSize[0] < 1200) {
          const r = cy.container().getBoundingClientRect();
          const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
          if (document.body.dataset.sbopen !== '0' || !document.querySelector('#sb-scrim').hidden ||
              !hit?.closest('#cy')) error('start: sidebar or scrim intercepted the canvas');
        }
        const counts = new Map();
        for (const item of vm.items.values()) {
          if (item.state !== 'done' && item.state !== 'cancelled') {
            counts.set(item.project, (counts.get(item.project) || 0) + 1);
          }
        }
        const first = [...vm.projects].sort((a, b) =>
          (counts.get(b.name) || 0) - (counts.get(a.name) || 0) || a.name.localeCompare(b.name))[0];
        const opened = cy.nodes('.project-compound');
        if (!first || opened.length !== 1 || opened[0].data('project') !== first.name) {
          error('start: expected exactly one open project, ' + first?.name);
        } else inspect(opened[0], 'start ' + first.name);
        if (location.hash.length >= 1024) error('start: graph hash is ' + location.hash.length + ' characters');
        if (probeSize[0] === 1024 && window.probeFixtureControls) {
          await step('checking address controls with browser input');
          await window.probeFixtureControls({click, key, inside, ready, error, cy, ui, vm});
        }
        const snapshot = PlanPage.state.snapshot;
        const question = (snapshot.questions || []).find(row => vm.items.has(row.item) && row.status === 'open');
        if (question) {
          PlanUI.Pages.show('needs');
          const link = document.getElementById('ny-row-' + question.id)?.querySelector('a.ny-id');
          if (!link) error('Needs you: missing ID link for ' + question.id);
          else {
            await click(link);
            await delay(60);
            if (ui.get('sel') !== question.item || PlanUI.Pages.current() !== 'needs') {
              error('Needs you: ID link did not select in place');
            }
            PlanPage.selectNode(null);
          }
          PlanUI.Pages.show('graph');
        }
        PlanUI.Pages.show('hosts');
        if (PlanUI.Pages.current() !== 'hosts' || !location.hash.includes('pg=hosts')) {
          throw new Error('Hosts page did not write its deep link');
        }
        resume('restoring Hosts page', {first: first?.name});
        return;
      }

      if (stored.kind === 'restoring Hosts page') {
        const tab = document.getElementById('tab-hosts'), panel = document.getElementById('panel-hosts');
        if (PlanUI.Pages.current() !== 'hosts' || panel.hidden ||
            tab.getAttribute('aria-controls') !== panel.id || tab.getAttribute('aria-selected') !== 'true' ||
            panel.getAttribute('role') !== 'tabpanel' || panel.getAttribute('aria-labelledby') !== tab.id) {
          error('reload did not restore the Hosts page');
        }
        PlanUI.Pages.show('graph');
        await ready();
        const historyLength = history.length;
        PlanUI.Pages.show('progress');
        if (PlanUI.Pages.current() !== 'progress' || !location.hash.includes('pg=progress')) {
          error('page change was not written to the hash');
        }
        ui.set('query', 'probe');
        ui.set('query', '');
        if (history.length !== historyLength + 1) error('page or search created the wrong number of history entries');
        history.back();
        await delay(400);
        await ready();
        if (PlanUI.Pages.current() !== 'graph') throw new Error('Back did not restore the graph page');

        if (probeSize[0] <= 700) {
          await step('opening projects with stored phone focus');
          resume('restoring phone focus', {first: stored.first}, '#fp=all');
          return;
        }
      } else if (stored.kind === 'restoring phone focus' && ui.get('focusProject') !== 'all') {
        error('phone reload did not restore focus');
      }

      let selected, stableChecked = false;
      for (const project of vm.projects) {
        await step('opening ' + project.name);
        const card = () => cy.getElementById('pc:' + project.name);
        const open = () => cy.getElementById('p:' + project.name);
        if (open().length) await close(open(), 'pc:' + project.name, project.name);
        if (!card().length) { error(project.name + ': closed project missing'); continue; }
        if (!await tap(card(), () => open().length)) { error(project.name + ': open box missing'); continue; }
        inspect(open(), project.name);

        const kinds = new Map();
        for (const phase of project.phases) {
          const kind = phase.name === '' ? 'unnamed' :
            phase.keys.length > PlanUI.nodeBudget(ui.get()) ? 'budgeted' : 'named';
          if (!kinds.has(kind)) kinds.set(kind, phase);
        }
        for (const [kind, phase] of kinds) {
          const id = project.name + '|' + phase.name;
          await step('opening phase ' + id);
          const stub = () => cy.getElementById('phc:' + id);
          const compound = () => cy.getElementById('ph:' + id);
          if (compound().length) await close(compound(), 'phc:' + id, id);
          if (!stub().length) { error(id + ': closed phase missing'); continue; }
          if (kind === 'unnamed' && !stub().data('label').startsWith('No phase')) {
            error(id + ': closed box is missing its No phase label');
          }
          if (!await tap(stub(), () => compound().length)) { error(id + ': open box missing'); continue; }
          inspect(compound(), id);
          if (!compound().length) continue;
          if (kind === 'budgeted' && !cy.getElementById('more:' + id).length) {
            error(id + ': node budget did not produce a more box');
          }
          const task = compound().children('.task-node').sort((a, b) =>
            a.position().x - b.position().x || a.position().y - b.position().y).first();
          if (!task.length) { error(id + ': no task in opened phase'); continue; }
          if (!stableChecked) { await stable(task); stableChecked = true; }
          if (!selected || kind === 'unnamed') selected = {key: task.data('key'), id, project: project.name};
          await close(compound(), 'phc:' + id, id);
        }
      }

      if (!selected) throw new Error('reload could not be exercised: no opened phase had a task');
      const other = Array.from(vm.items.values()).find(item => item.project !== stored.first) ||
        vm.items.get(selected.key);
      const patch = PlanUI.revealPatch(vm, ui.get(), selected.key) || {};
      if (ui.get('focusProject')) patch.focusProject = selected.project;
      ui.patch(patch);
      await ready();
      const task = cy.getElementById('t:' + selected.key);
      if (!task.length) throw new Error('could not reopen phase ' + selected.id + ' for the reload check');
      const tapped = await tap(task, () => ui.get('sel') === selected.key);
      if (location.hash.length >= 1024) error('expanded graph hash is ' + location.hash.length + ' characters');
      if (!tapped || ui.get('sel') !== selected.key) error('task tap did not select ' + selected.key);
      history.back();
      await delay(400);
      if (ui.get('sel') === selected.key || PlanUI.Pages.current() !== 'graph') {
        error('Back did not undo task selection');
      }
      history.forward();
      await delay(400);
      if (ui.get('sel') !== selected.key) error('Forward did not restore task selection');
      resume('restoring selection', {key: selected.key, other: other.key});
      return;
    } catch (fault) {
      error(fault.stack || fault);
      await send('result', faults);
      return;
    }
  });
})();
"#;
