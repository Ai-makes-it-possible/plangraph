//! Resolve the static inputs to a test's collection across immutable modules.
use super::{
    cases::Case,
    collect::{self, Binding, Import, Inventory},
    read_blob,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
};

type Module = Rc<Inventory>;

pub(super) struct Collected {
    pub cases: Option<Vec<Case>>,
    pub signature: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct Cache(BTreeMap<(String, String), Module>);

impl Cache {
    /// Cache parsed modules by exact tree and path while resolving a range.
    fn get(&mut self, root: &Path, rev: &str, path: &str) -> Result<Module, String> {
        let key = (rev.into(), path.into());
        if let Some(module) = self.0.get(&key) {
            return Ok(Rc::clone(module));
        }
        let module = read_blob(root, rev, path)?.map_or_else(
            || Ok(Inventory::default()),
            |source| collect::inventory(&source).map_err(|error| format!("{rev}:{path}: {error}")),
        )?;
        let module = Rc::new(module);
        self.0.insert(key, Rc::clone(&module));
        Ok(module)
    }
}

struct Resolver<'a> {
    root: &'a Path,
    rev: &'a str,
    scopes: Vec<(String, Module)>,
    modules: &'a mut Cache,
    signature: BTreeMap<String, String>,
    visited_fixtures: BTreeSet<(String, String)>,
    visited_bindings: BTreeSet<(String, String)>,
    opaque: bool,
}

impl Resolver<'_> {
    /// Load explicit repo-local module candidates in pytest import order.
    fn imports(&mut self, path: &str, origin: &Import) -> Result<Vec<(String, Module)>, String> {
        let parent = Path::new(path).parent().unwrap_or(Path::new(""));
        let levels = origin
            .module
            .bytes()
            .take_while(|byte| *byte == b'.')
            .count();
        let relative = origin.module[levels..].replace('.', "/");
        let bases: Vec<PathBuf> = if levels > 0 {
            parent
                .ancestors()
                .nth(levels - 1)
                .into_iter()
                .map(Path::to_path_buf)
                .collect()
        } else {
            [parent, Path::new(""), Path::new("src"), Path::new("tests")]
                .into_iter()
                .map(Path::to_path_buf)
                .collect()
        };
        let mut found = Vec::new();
        for base in bases {
            let target = base.join(&relative);
            let mut paths = vec![target.join("__init__.py")];
            if !relative.is_empty() {
                paths.push(target.with_extension("py"));
            }
            if !origin.member.is_empty() && origin.member != "*" {
                paths.push(target.join(&origin.member).with_extension("py"));
                paths.push(target.join(&origin.member).join("__init__.py"));
            }
            for path in paths {
                let name = path.to_str().ok_or("invalid Python import path")?;
                let module = self.modules.get(self.root, self.rev, name)?;
                found.push((name.into(), module));
            }
        }
        Ok(found)
    }

    /// Track source bindings recursively, including named resources in imported modules.
    fn binding(&mut self, path: &str, module: &Module, name: &str) -> Result<(), String> {
        if !self.visited_bindings.insert((path.into(), name.into())) {
            return Ok(());
        }
        if let Some(binding) = module.bindings.get(name) {
            self.record(path, name, module, binding)?;
        } else if let Some(import) = module.imports.get(name) {
            self.signature.insert(
                format!("{path}:import:{name}"),
                format!("{}:{}", import.module, import.member),
            );
            for (file, source) in self.imports(path, import)? {
                if import.member.is_empty() || import.member == "*" {
                    for member in source.bindings.keys() {
                        self.binding(&file, &source, member)?;
                    }
                } else {
                    self.binding(&file, &source, &import.member)?;
                }
            }
        }
        Ok(())
    }

    /// Record one collection source and recursively track its referenced bindings.
    fn record(
        &mut self,
        path: &str,
        label: &str,
        module: &Module,
        binding: &Binding,
    ) -> Result<(), String> {
        self.signature
            .insert(format!("{path}:{label}"), binding.signature.clone());
        for name in &binding.names {
            self.binding(path, module, name)?;
            // Include member bindings from an imported module used via an alias.
            if let Some(import) = module
                .imports
                .get(name)
                .filter(|import| import.member.is_empty())
            {
                for (file, source) in self.imports(path, import)? {
                    for member in &binding.names {
                        self.binding(&file, &source, member)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Follow fixture definitions and re-exports through their defining module.
    fn fixture(&mut self, path: &str, module: &Module, name: &str) -> Result<bool, String> {
        let key = (path.into(), name.into());
        if !self.visited_fixtures.insert(key.clone()) {
            return Ok(false);
        }
        let result = self.fixture_at(path, module, name);
        self.visited_fixtures.remove(&key);
        result
    }

    /// Check the fixture in one defining module before falling back to visible scopes.
    fn fixture_at(&mut self, path: &str, module: &Module, name: &str) -> Result<bool, String> {
        if let Some(fixture) = module.fixtures.get(name) {
            self.opaque |= fixture.parametrized;
            self.record(
                path,
                &format!("fixture:{name}"),
                module,
                &fixture.collection,
            )?;
            for dependency in &fixture.dependencies {
                self.dependency(path, module, dependency)?;
            }
            return Ok(true);
        }
        match module.imports.get(name).or_else(|| module.imports.get("*")) {
            Some(import) => {
                self.binding(path, module, name)?;
                let member = if import.member == "*" || import.member.is_empty() {
                    name
                } else {
                    &import.member
                };
                for (file, source) in self.imports(path, import)? {
                    if self.fixture(&file, &source, member)? {
                        return Ok(true);
                    }
                    self.binding(&file, &source, member)?;
                }
                Ok(false)
            }
            None => Ok(false),
        }
    }

    /// Resolve fixture closure from the defining module and nearest pytest conftest.
    fn dependency(&mut self, path: &str, module: &Module, name: &str) -> Result<(), String> {
        if self.fixture(path, module, name)? {
            return Ok(());
        }
        for (path, module) in self.scopes.clone() {
            if self.fixture(&path, &module, name)? {
                return Ok(());
            }
        }
        self.binding(path, module, name)?;
        for (path, module) in self.scopes.clone() {
            self.binding(&path, &module, name)?;
        }
        if !matches!(
            name,
            "request"
                | "monkeypatch"
                | "tmp_path"
                | "tmp_path_factory"
                | "tmpdir"
                | "tmpdir_factory"
                | "capsys"
                | "capsysbinary"
                | "capfd"
                | "capfdbinary"
                | "caplog"
                | "recwarn"
                | "pytestconfig"
                | "cache"
                | "record_property"
                | "record_xml_attribute"
                | "record_testsuite_property"
                | "doctest_namespace"
        ) {
            self.signature
                .insert(format!("unresolved fixture {name}"), String::new());
            self.opaque = true;
        }
        Ok(())
    }
}

/// Resolve test cases and the collection inputs used to compare unenumerable snapshots.
pub(super) fn tests(
    root: &Path,
    revision: &str,
    path: &str,
    modules: &mut Cache,
) -> Result<BTreeMap<String, Collected>, String> {
    let source = modules.get(root, revision, path)?;
    if source.tests.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut scopes = vec![(path.into(), Rc::clone(&source))];
    for dir in Path::new(path)
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
    {
        let hook = dir.join("conftest.py");
        let hook = hook.to_str().ok_or("invalid conftest path")?;
        let module = modules.get(root, revision, hook)?;
        scopes.push((hook.into(), module));
    }
    let mut output = BTreeMap::new();
    for (name, test) in &source.tests {
        let mut resolver = Resolver {
            root,
            rev: revision,
            scopes: scopes.clone(),
            modules,
            signature: BTreeMap::new(),
            visited_fixtures: BTreeSet::new(),
            visited_bindings: BTreeSet::new(),
            opaque: test.cases.is_err(),
        };
        resolver.record(path, "collection", &source, &test.collection)?;
        for (file, scope) in &scopes {
            for (index, hook) in scope.hooks.iter().enumerate() {
                resolver.opaque = true;
                resolver.record(file, &format!("hook:{index}"), scope, hook)?;
            }
            for (name, fixture) in &scope.fixtures {
                if fixture.autouse {
                    resolver.dependency(path, &source, name)?;
                }
            }
            // An imported fixture may be autouse even without a function argument.
            for (name, import) in &scope.imports {
                if import.member.is_empty() {
                    continue;
                }
                for (_, module) in resolver.imports(file, import)? {
                    if module.fixtures.values().any(|fixture| fixture.autouse) {
                        resolver.dependency(path, &source, name)?;
                        break;
                    }
                }
            }
        }
        for fixture in &test.fixtures {
            resolver.dependency(path, &source, fixture)?;
        }
        output.insert(
            name.clone(),
            Collected {
                cases: (!resolver.opaque).then(|| test.cases.as_ref().unwrap().clone()),
                signature: resolver
                    .signature
                    .into_iter()
                    .map(|(key, value)| {
                        let local = key
                            .strip_prefix(path)
                            .filter(|suffix| suffix.starts_with(':'));
                        let key = if let Some(suffix) = local {
                            format!("test module{suffix}")
                        } else {
                            key
                        };
                        (key, value)
                    })
                    .collect(),
            },
        );
    }
    Ok(output)
}
