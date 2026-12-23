# Agent Guidelines

**Read `CODEBASE_MAP.txt` first; keep it updated** (create it if it does not exist yet). It is a routing table: which crate and module owns what, and where every IPC message, `gluectl` command, action, config section and cross-process flow (wm ↔ panel ↔ ctl) lives. Update it in the same commit as any change that adds, removes, renames or moves a crate, module, IPC message, CLI command, action or cross-process flow.

Keep the map small. One or two lines per file saying what it owns; no function, struct or field lists, no descriptions of behaviour, no constants or timings. A change inside a file (a new function, a new option, a tweak) does not touch the map. Explanations of why something is done belong in a comment next to the code.

## Formatting & Lints

- Code must be `rustfmt`-clean (`cargo fmt --all`) and build without warnings.
- Run `cargo clippy --workspace --all-targets` and fix new lints rather than silencing them; if an `#[allow(...)]` is truly needed, add a comment saying why.
- Shared types and anything crossing process boundaries (IPC messages, actions, config) belong in `glue-common`, not duplicated across crates.

## Builds & Testing

The user is usually working in a glue session on this machine while changes are made, and tries them there. Keep the machine quiet and leave that session alone:

- **Incremental debug builds only.** Plain `cargo build`, `cargo clippy --workspace --all-targets` and `cargo fmt --all` are fine at any time; they share the `target/debug` cache and rebuild in a second or two. Never use `--profile quick` or `--release` unless the user asks for that profile: they recompile everything optimized and load every core.
- **Do not run tests or start test sessions unless asked.** No `cargo test`, no headless compositors or throwaway sessions to try a change. The user says when they want testing.
- **Never touch the running session.** Do not run `scripts/dev-session` or `glue-session`, do not `pkill` / restart `gluewm`, `glue-panel` or `river` (the names match the user's own processes), do not send actions with `gluectl`, and do not talk to the user's session D-Bus or open windows on their display. Anything that was asked to run goes in an isolated environment (own `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, own bus) and is cleaned up afterwards.
- Run cargo through the dev shell (`nix develop --command ...`), batching commands into one invocation instead of re-entering it for each.
- In the end-of-task summary, say plainly what was not built, run or tested, and how the user can try it.

## Vertical Spacing (Blank Lines)

`rustfmt` does not decide blank lines, so follow a strict structural rule rather than grouping statements by logical relatedness:

- **Keep consecutive single-line statements together** with no blank lines between them, even when they are logically unrelated.
- **Separate anything that spans multiple lines** from adjacent single-line statements and from other multi-line blocks with a blank line, even when they are logically related (do not add blank lines immediately after a block's opening brace or before its closing brace).
- This applies to **both** compound blocks (`if`/`else`, `if let`, `for`, `while`, `loop`, `match`, closures with a block body, `unsafe` blocks) **and** single statements that `rustfmt` wraps across multiple lines (multi-line function calls, method chains, `let` bindings, struct literals, `vec![...]`). If a statement spans more than one line, treat it as a block.
- **Treat a leading comment and the code it describes as a block**: keep the comment directly attached to the code it describes (no blank line after the comment), and surround the whole comment + code unit with blank lines like any other multi-line block:
  - A comment followed by a single-line statement forms a multi-line unit, so place a blank line before the comment and after the statement.
  - When a comment describes several consecutive single-line statements, keep them grouped directly under the comment, then add a blank line before the unrelated statements that follow.
- **Exception for collection literals and `match` arms**: inside array/`vec!` literals, struct literals and between `match` arms, do **not** add blank lines before comments or between multi-line items; keep elements and their comments compact.
- Separate items (`fn`, `struct`, `enum`, `impl`, `mod`, `const` with a doc comment) with one blank line, as `rustfmt` expects; consecutive `use` lines stay together.

Example:

```rust
some_action();
let a = 5;
let x = "something".len();

if a < 4 {
    do_something();
}

let b = 49;
other_action();

// Leading comments belong to the block, so the blank line goes before the comment.
let result = compute(
    a,
    b,
    true,
);

let c = result + 1;

// A commented single line is also treated as a block.
let limit = 10;

let d = c + limit;

// Group consecutive lines together when the comment describes all of them.
prepare_input();
run_step();
save_output();

unrelated_action();

for item in &mut items {
    item.count += 1;

    if item.count > 4 {
        println!("ok");
    } else {
        println!("what");
    }

    item.count += 2;
    println!("{}", item.count);
}

let label = match state {
    // Match arms stay compact, comments included.
    State::Idle => "idle",
    State::Busy { job } => {
        log::debug!("busy with {job}");
        "busy"
    }
    State::Done => "done",
};

let keybindings = [
    // Tabs
    Binding {
        action: Action::NewTab,
        keys: "Ctrl+Shift+T",
    },
    // Splits (no blank line between items inside a collection)
    Binding {
        action: Action::SplitRight,
        keys: "Ctrl+Shift+D",
    },
];

let something = 45;
let m = String::from("another line");
```

## Comments

- Add clear, helpful comments whenever logic is complex, non-obvious, or hard to follow, explaining the intent or why an approach is used.
- When implementing new functions, include a brief comment describing what the function does: a `///` doc comment for `pub` / `pub(crate)` items (functions, structs, enums, fields, variants that need it), and a `///` or `//` comment on private helpers. Use `//!` at the top of a module to say what it owns when that is not obvious from its name.
- Document `unsafe` blocks with a `// SAFETY:` comment explaining why the invariants hold.
- Avoid redundant comments that just restate obvious code; focus on making non-trivial behavior easy to understand at a glance.

## Error Handling

- Do not `unwrap()` / `expect()` on anything that can fail at runtime (I/O, IPC, D-Bus, Wayland, config parsing); propagate with `?` or log and recover. A window manager or panel must not crash on bad input. `expect()` is fine for true invariants, with a message saying what invariant was broken.
- Log through the `log` crate macros, not `println!` / `eprintln!`.

## Sanity Checks & Pushback

- If a request seems excessive, questionable, or would require a large refactor, heavy new dependencies (especially crates with large dependency trees or new system libraries), breaking changes to the config format or IPC protocol, or anything otherwise drastic, **stop and warn the user first** instead of going straight ahead with it. Explain the tradeoffs, propose simpler alternatives if applicable, or ask clarifying questions to confirm before proceeding.

## End-of-Task Summary

At the end of a task, after summarizing what was done:

- **Vibe check**: Add a short, honest note on how the changes felt — e.g. whether they came out clean, proper, useful, and well-fitted to the codebase, or if anything felt awkward, hacky, fragile, or odd.
- **Suggested follow-ups**: If something obvious was left out of the request, or an adjacent, useful piece can be done right away to round out the work, briefly suggest it at the end so nothing important gets missed.

## Dependencies

When adding or removing dependencies, update every place that declares them:

- The crate's `Cargo.toml`, and the root `Cargo.toml` `[workspace.dependencies]` when the crate is shared by more than one member (members then use `dep = { workspace = true }`).
- `Cargo.lock` (commit it; `flake.nix` builds from it via `cargoLock.lockFile`).
- `flake.nix`: system libraries go in `buildDeps` (used by both the package and the devShell); build tools go in `nativeBuildInputs` of both.
- `THIRD_PARTY.md` (crate name + license), if present.

## Readme

If something changed and the README must be updated, do that. Same for `CODEBASE_MAP.txt` and the docs in `docs/` (e.g. `docs/CONFIG.md` and `crates/glue-common/default-config.toml` when config options change).
