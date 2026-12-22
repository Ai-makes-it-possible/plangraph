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
      const inside = node => {
        const inset = PlanUI.sheetInset(), b = box(node);
        return node.visible() && b.w >= 1 && b.h >= 1 &&
          b.x1 >= inset.left - 2 && b.y1 >= inset.top - 2 &&
          b.x2 <= cy.width() - inset.right + 2 && b.y2 <= cy.height() - inset.bottom + 2;
      };
      const tap = (node, point = copyPoint(node.renderedPosition())) => {
        const z = cy.zoom(), pan = cy.pan();
        node.emit({type: 'tap', renderedPosition: point,
                   position: {x: (point.x - pan.x) / z, y: (point.y - pan.y) / z}});
      };
      const stable = async task => {
        const take = () => ({zoom: cy.zoom(), pan: copyPoint(cy.pan()),
          positions: new Map(cy.nodes().map(node => [node.id(), copyPoint(node.position())]))});
        const check = (before, label) => {
          if (drift(before.pan, cy.pan()) > 1) error(label + ': camera pan changed');
          if (Math.abs(cy.zoom() - before.zoom) > 0.0005) error(label + ': camera zoom changed');
          if (cy.nodes().length !== before.positions.size || cy.nodes().some(node => {
            const p = before.positions.get(node.id());
            return !p || drift(p, node.position()) > 0.01;
          })) error(label + ': graph nodes moved');
        };
        const before = take();
        tap(task);
        await ready();
        if (ui.get('sel') !== task.data('key') || document.getElementById('details').hidden) {
          error('task tap did not open details for ' + task.data('key'));
        }
        check(before, 'opening details');
        cy.panBy({x: 15, y: 22});
        const panned = take();
        document.querySelector('.details-close').click();
        const canvas = cy.container(), width = canvas.style.width;
        canvas.style.width = (canvas.clientWidth - 32) + 'px';
        try {
          window.dispatchEvent(new Event('resize'));
          await ready();
          check(panned, 'closing details and resizing');
        } finally {
          canvas.style.width = width;
        }
        await ready();
      };
      const inspect = (node, label) => {
        if (!node.length) { error(label + ': open box missing'); return; }
        const children = node.children();
        const count = children.filter(inside).length;
        if (!children.length || count < children.length * 0.9) {
          error(label + ': ' + count + '/' + children.length + ' children inside canvas');
        }
        const visible = new Set(node.descendants().map(child => child.id()));
        const rendered = key => {
          const item = vm.items.get(key);
          if (!item) return null;
          return ['t:' + key, 'phc:' + item.project + '|' + item.phase, 'pc:' + item.project]
            .find(id => cy.getElementById(id).length);
        };
        const needsEdge = Array.from(vm.items.values()).some(item => {
          const to = rendered(item.key);
          return to && item.deps.some(dep => {
            const from = rendered(dep);
            return from && from !== to && (visible.has(from) || visible.has(to));
          });
        });
        if (needsEdge && !cy.edges().some(edge => edge.visible() &&
          [edge.source(), edge.target()].some(end => visible.has(end.id()) && inside(end)))) {
          error(label + ': no drawable edges for the open box');
        }
      };
      const close = async (node, id, label) => {
        const b = box(node);
        const point = {x: (b.x1 + b.x2) / 2, y: b.y1 + 10 * cy.zoom()};
        const zoom = cy.zoom();
        tap(node, point);
        await ready();
        const closed = cy.getElementById(id);
        if (!closed.length || drift(closed.renderedPosition(), point) > 4 || cy.zoom() !== zoom) {
          error(label + ': close moved the header or changed zoom');
        }
      };
      const taskInView = (key, label) => {
        const task = cy.getElementById('t:' + key);
        if (ui.get('sel') !== key || !task.length || !inside(task)) {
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
        const snapshot = PlanPage.state.snapshot;
        const question = (snapshot.questions || []).find(row => vm.items.has(row.item) && row.status === 'open');
        if (question) {
          PlanUI.Pages.show('needs');
          const link = document.getElementById('ny-row-' + question.id)?.querySelector('a.ny-id');
          if (!link) error('Needs you: missing ID link for ' + question.id);
          else {
            link.click();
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
        tap(card());
        await ready();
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
          tap(stub());
          await ready();
          inspect(compound(), id);
          if (!compound().length) continue;
          if (kind === 'budgeted' && !cy.getElementById('more:' + id).length) {
            error(id + ': node budget did not produce a more box');
          }
          const task = compound().children('.task-node').first();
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
      tap(task);
      await ready();
      if (location.hash.length >= 1024) error('expanded graph hash is ' + location.hash.length + ' characters');
      if (ui.get('sel') !== selected.key) error('task tap did not select ' + selected.key);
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
