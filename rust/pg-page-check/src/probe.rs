//! Browser-side observations through the page's real store and tap handlers.

pub const SCRIPT: &str = r#"
(() => {
  const faults = [];
  const error = message => faults.push(String(message));
  window.addEventListener('error', event => error(event.message || 'script failed to load'));
  window.addEventListener('unhandledrejection', event => error(event.reason));
  const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
  window.addEventListener('load', async () => {
    try {
      await delay(800);
      const {ui, vm} = PlanUI.app;
      const cy = PlanUI.GraphView.getCy();
      const stored = JSON.parse(sessionStorage.getItem("pg-page-check-reload"));
      const box = node => node.renderedBoundingBox({includeLabels: false, includeOverlays: false});
      const ready = async () => {
        await window.__pgLayoutIdle();
        await delay(320);
        if (document.querySelector('#graph-engine-banner:not([hidden])')) {
          error('graph engine reported a layout failure');
        }
      };
      const tap = (node, point) => {
        const z = cy.zoom(), pan = cy.pan();
        node.emit({type: 'tap', renderedPosition: point,
                   position: {x: (point.x - pan.x) / z, y: (point.y - pan.y) / z}});
      };
      const selectStable = async key => {
        const before = cy.zoom(), pan = cy.pan();
        const positions = new Map(cy.nodes().map(node => [node.id(), node.position()]));
        PlanPage.selectNode(key);
        await ready();
        if (ui.get('sel') !== key || document.getElementById('details').hidden) {
          error('selection did not open details for ' + key);
        }
        PlanPage.selectNode(null);
        window.dispatchEvent(new Event("resize"));
        await ready();
        if (Math.hypot(pan.x - cy.pan().x, pan.y - cy.pan().y) > 1) error("details or resize reset pan");
        if (cy.zoom() !== before || cy.nodes().some(node => {
          const p = positions.get(node.id()), q = node.position();
          return !p || Math.hypot(p.x - q.x, p.y - q.y) > 0.01;
        })) error('selection changed zoom or node positions');
      };
      const edgesExpected = () => Array.from(vm.items.values()).some(item =>
        item.deps.some(dep => {
          const from = PlanUI.repOf(vm, ui.get(), dep);
          const to = PlanUI.repOf(vm, ui.get(), item.key);
          return from && to && from.id !== to.id;
        }));
      const inspect = (node, label) => {
        const children = node.children();
        const inset = PlanUI.sheetInset();
        const inside = children.filter(child => {
          const b = box(child);
          return child.visible() && b.w > 0 && b.h > 0 &&
            b.x1 >= inset.left - 2 && b.y1 >= inset.top - 2 &&
            b.x2 <= cy.width() - inset.right + 2 && b.y2 <= cy.height() - inset.bottom + 2;
        }).length;
        if (!children.length || inside < children.length * 0.9) {
          error(label + ': ' + inside + '/' + children.length + ' children inside canvas');
        }
        if (edgesExpected() && !cy.edges().some(edge => edge.visible())) {
          error(label + ': no drawable edges');
        }
      };
      await ready();
      if (stored) {
        const task = cy.getElementById('t:' + stored.key), b = box(task);
        if (ui.get('sel') !== stored.key || !task.length || !task.visible() ||
            b.x1 < -2 || b.y1 < -2 || b.x2 > cy.width() + 2 || b.y2 > cy.height() + 2) {
          error('reload did not restore selected task and open phase');
        }
        sessionStorage.removeItem('pg-page-check-reload');
        faults.unshift(...stored.faults);
        finish();
        return;
      }
      if (location.hash.length >= 1024) error('start: graph hash is ' + location.hash.length + ' characters');
      const hostsState = sessionStorage.getItem('pg-page-check-hosts');
      if (!hostsState) {
        PlanUI.Pages.show('hosts');
        if (PlanUI.Pages.current() === 'hosts' && location.hash.includes('pg=hosts')) {
          sessionStorage.setItem('pg-page-check-hosts', 'reload');
          location.reload();
          return;
        }
        error('Hosts page did not write its deep link');
      }
      if (hostsState === 'reload') {
        const tab = document.getElementById('tab-hosts');
        const panel = document.getElementById('panel-hosts');
        if (PlanUI.Pages.current() !== 'hosts' || panel.hidden ||
            tab.getAttribute('aria-controls') !== panel.id || tab.getAttribute('aria-selected') !== 'true' ||
            panel.getAttribute('role') !== 'tabpanel' || panel.getAttribute('aria-labelledby') !== tab.id) {
          error('reload did not restore the Hosts page');
        }
        sessionStorage.setItem('pg-page-check-hosts', 'checked');
        PlanUI.Pages.show('graph');
        await ready();
      }
      const historyLength = history.length;
      PlanUI.Pages.show('progress');
      if (PlanUI.Pages.current() !== 'progress' || !location.hash.includes('pg=progress')) {
        error('page change was not written to the hash');
      }
      ui.set('query', 'probe');
      ui.set('query', '');
      if (history.length !== historyLength + 1) error('page or search created the wrong number of history entries');
      else {
        history.back();
        await delay(500);
        if (PlanUI.Pages.current() !== 'graph') error('Back did not restore the graph page');
      }
      const opened = cy.nodes('.project-compound');
      if (!opened.length) error('start: no open project');
      for (const node of opened) inspect(node, 'start ' + node.id());
      if (vm.items.size) await selectStable(vm.items.keys().next().value);
      const close = async (node, closed, label) => {
        const b = box(node);
        const point = {x: (b.x1 + b.x2) / 2, y: b.y1 + 10 * cy.zoom()};
        const zoom = cy.zoom();
        tap(node, point);
        await ready();
        const pos = closed().renderedPosition();
        if (!closed().length || Math.hypot(pos.x - point.x, pos.y - point.y) > 4 || cy.zoom() !== zoom) {
          error(label + ': close moved the header or changed zoom');
        }
      };
      let selected = null;
      for (const project of vm.projects) {
        const closed = () => cy.getElementById('pc:' + project.name);
        const open = () => cy.getElementById('p:' + project.name);
        if (!closed().length && open().length) await close(open(), closed, project.name);
        if (!closed().length) {
          error(project.name + ': closed project missing');
          continue;
        }
        tap(closed(), closed().renderedPosition());
        await ready();
        inspect(open(), project.name);
        const phase = open().children('.phase-collapsed').first();
        if (phase.length) {
          const id = phase.id().slice(4);
          tap(phase, phase.renderedPosition());
          await ready();
          const compound = cy.getElementById('ph:' + id);
          inspect(compound, id);
          if (compound.length) {
            await close(compound, () => cy.getElementById('phc:' + id), id);
            if (project === vm.projects.at(-1)) {
              const closedPhase = cy.getElementById('phc:' + id);
              tap(closedPhase, closedPhase.renderedPosition());
              await ready();
              const task = cy.getElementById('ph:' + id).children('.task-node').first();
              if (task.length) { selected = task.data('key'); tap(task, task.renderedPosition()); }
            }
          }
        }
      }
      if (selected) {
        if (location.hash.length >= 1024) error('expanded graph hash is ' + location.hash.length + ' characters');
        if (ui.get('sel') !== selected) error('task tap did not select ' + selected);
        else {
          history.back();
          await delay(500);
          if (ui.get('sel') === selected || PlanUI.Pages.current() !== 'graph') {
            error('Back did not undo the task selection');
          }
          history.forward();
          await delay(500);
          if (ui.get('sel') !== selected) error('Forward did not restore the task selection');
        }
        sessionStorage.setItem('pg-page-check-reload', JSON.stringify({key: selected, faults}));
        location.reload();
        return;
      }
    } catch (fault) {
      error(fault.stack || fault);
    }
    finish();
  });
  function finish() {
    const result = document.createElement('script');
    result.id = 'pg-page-check-result';
    result.type = 'application/json';
    result.textContent = JSON.stringify(faults).replaceAll('<', '\\u003c');
    document.body.appendChild(result);
  }
})();
"#;
