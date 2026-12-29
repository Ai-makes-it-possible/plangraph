//! Check process command construction, not unrelated value constructors.
use std::collections::HashMap;
use syn::{visit::Visit, Expr, ExprCall, ExprLit, Item, Lit, UseTree};

#[derive(Default)]
struct Guard {
    aliases: HashMap<String, String>,
    /// The program of each command that a variable holds.
    commands: HashMap<String, String>,
    git_commands: usize,
    git_reads: usize,
    invalid: bool,
}
/// The one Git command of the collector: it reads the address of a checkout's origin.
const GIT_READ: [&str; 3] = ["remote", "get-url", "origin"];
/// The program that a command starts, when the source names it.
fn program(call: &ExprCall) -> Option<String> {
    match call.args.first() {
        Some(Expr::Lit(ExprLit {
            lit: Lit::Str(name),
            ..
        })) => Some(name.value()),
        _ => None,
    }
}
/// Whether the arguments are exactly the approved Git read, all of them literal.
fn reads_origin(call: &syn::ExprMethodCall) -> bool {
    let Some(Expr::Array(words)) = call.args.first() else {
        return false;
    };
    let words: Vec<_> = words
        .elems
        .iter()
        .map(|word| match word {
            Expr::Lit(ExprLit {
                lit: Lit::Str(word),
                ..
            }) => word.value(),
            _ => String::new(),
        })
        .collect();
    call.method == "args" && words == GIT_READ
}
fn imports(tree: &UseTree, prefix: &str, aliases: &mut HashMap<String, String>) {
    match tree {
        UseTree::Path(p) => imports(&p.tree, &format!("{prefix}{}::", p.ident), aliases),
        UseTree::Name(n) => {
            aliases.insert(n.ident.to_string(), format!("{prefix}{}", n.ident));
        }
        UseTree::Rename(r) => {
            aliases.insert(r.rename.to_string(), format!("{prefix}{}", r.ident));
        }
        UseTree::Group(g) => {
            for item in &g.items {
                imports(item, prefix, aliases);
            }
        }
        UseTree::Glob(_) => {}
    }
}
impl Guard {
    fn command(&self, call: &ExprCall) -> bool {
        let Expr::Path(path) = &*call.func else {
            return false;
        };
        let mut parts: Vec<_> = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        if parts.last().is_none_or(|s| s != "new") {
            return false;
        }
        parts.pop();
        let mut name = parts.join("::");
        for _ in 0..self.aliases.len() + 1 {
            let (first, rest) = name.split_once("::").unwrap_or((&name, ""));
            let Some(alias) = self.aliases.get(first) else {
                break;
            };
            let next = if rest.is_empty() {
                alias.clone()
            } else {
                format!("{alias}::{rest}")
            };
            if next == name {
                break;
            }
            name = next;
        }
        matches!(
            name.as_str(),
            "std::process::Command" | "tokio::process::Command"
        )
    }
}
impl<'ast> Visit<'ast> for Guard {
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if let (syn::Pat::Ident(binding), Some(init)) = (&local.pat, &local.init) {
            if let Expr::Call(call) = &*init.expr {
                if self.command(call) {
                    let program = program(call).unwrap_or_default();
                    self.commands.insert(binding.ident.to_string(), program);
                }
            }
        }
        syn::visit::visit_local(self, local);
    }
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if self.command(call) {
            match program(call).as_deref() {
                Some("ssh") => {}
                Some("git") => self.git_commands += 1,
                _ => self.invalid = true,
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        fn receiver(guard: &Guard, expr: &Expr) -> Option<String> {
            match expr {
                Expr::Call(call) if guard.command(call) => Some(program(call).unwrap_or_default()),
                Expr::Path(path) => {
                    let name = path.path.get_ident()?.to_string();
                    guard.commands.get(&name).cloned()
                }
                Expr::MethodCall(call) => receiver(guard, &call.receiver),
                _ => None,
            }
        }
        let started = ["arg", "args"]
            .iter()
            .any(|name| call.method == *name)
            .then(|| receiver(self, &call.receiver))
            .flatten();
        if let Some(program) = started {
            if program == "git" {
                let approved = reads_origin(call);
                self.git_reads += usize::from(approved);
                self.invalid |= !approved;
            }
            struct Words(bool);
            impl<'a> Visit<'a> for Words {
                fn visit_lit_str(&mut self, literal: &'a syn::LitStr) {
                    self.0 |= literal
                        .value()
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|word| ["claude", "opencode"].contains(&word));
                }
            }
            let mut words = Words(false);
            for arg in &call.args {
                words.visit_expr(arg);
            }
            self.invalid |= words.0;
        }
        syn::visit::visit_expr_method_call(self, call);
    }
    fn visit_item(&mut self, item: &'ast Item) {
        if matches!(item, Item::Mod(module) if module.ident == "tests") {
            return;
        }
        syn::visit::visit_item(self, item);
    }
}
fn collector_guard(source: &str) -> Guard {
    let tree = syn::parse_file(source).expect("valid Rust module");
    struct Imports(HashMap<String, String>);
    impl<'a> Visit<'a> for Imports {
        fn visit_item_use(&mut self, item: &'a syn::ItemUse) {
            imports(&item.tree, "", &mut self.0);
        }
        fn visit_item_type(&mut self, item: &'a syn::ItemType) {
            if let syn::Type::Path(path) = &*item.ty {
                self.0.insert(
                    item.ident.to_string(),
                    path.path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::"),
                );
            }
        }
    }
    let mut names = Imports(HashMap::new());
    names.visit_file(&tree);
    let mut guard = Guard {
        aliases: names.0,
        ..Guard::default()
    };
    guard.visit_file(&tree);
    guard.invalid |= guard.git_commands != guard.git_reads;
    guard
}
#[test]
fn process_commands_only() {
    for source in [
        r#"use std::process::Command; fn f() { Command::new("ssh").args(["host", "inventory"]); String::new(); Mutex::new(0); }"#,
        r#"use tokio::process as proc; type Runner = proc::Command; fn f() { Runner::new("ssh"); }"#,
        r#"use std::process::Command; fn f() { let mut git = Command::new("git"); git.current_dir(root).args(["remote", "get-url", "origin"]); }"#,
    ] {
        assert!(!collector_guard(source).invalid);
    }
    for source in [
        r#"use std::process::Command; fn f() { Command::new(program); }"#,
        r#"use std::process::Command as Runner; fn f() { Runner::new("sh"); }"#,
        r#"use tokio::process as proc; fn f() { proc::Command::new("ssh").args(["claude", "ps"]); }"#,
        r#"fn f() { std::process::Command::new("ssh").arg("opencode status"); }"#,
        r#"use std::process::{Command as Runner}; type Launch = Runner; fn f() { Launch::new("other"); }"#,
        r#"use std::process::Command; fn f() { let mut child = Command::new("ssh"); child.args(["claude", "ps"]); }"#,
        r#"use std::process::Command; fn f() { Command::new("git").args(["fetch", "origin"]); }"#,
        r#"use std::process::Command; fn f() { Command::new("git").args(["remote", "get-url", "origin"]).arg("--all"); }"#,
        r#"use std::process::Command; fn f() { Command::new("git").args(["remote", "get-url", remote]); }"#,
        r#"use std::process::Command; fn f() { let mut git = Command::new("git"); git.args(words); }"#,
        r#"use std::process::Command; fn f() { Command::new("git").output(); }"#,
    ] {
        assert!(collector_guard(source).invalid);
    }
}
/// Inventory modules read files and process state without starting agent runtimes.
#[test]
fn no_runtime_invocation() {
    for source in [
        include_str!("agent_view.rs"),
        include_str!("agent_view_projection.rs"),
        include_str!("agent_view_liveness.rs"),
        include_str!("agent_view_inventory.rs"),
        include_str!("agent_view_inventory_matches.rs"),
        include_str!("agent_view_inventory_lanes.rs"),
        include_str!("agent_view_harness.rs"),
        include_str!("agent_view_harness_checkout.rs"),
        include_str!("agent_view_harness_events.rs"),
        include_str!("agent_view_harness_walk.rs"),
        include_str!("agent_view_harness_wire.rs"),
        include_str!("agent_view_remote.rs"),
        include_str!("agent_view_ssh.rs"),
    ] {
        assert!(!collector_guard(source).invalid, "unsafe collector command");
    }
    assert!(include_str!("agent_view_ssh.rs").contains("pg-spawnd agents-view --json --local"));
    assert!(include_str!("cli.rs").contains("agent_view::execute"));
}
