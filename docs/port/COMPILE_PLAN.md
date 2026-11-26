# Plan: compiled Perl and a leaner runtime

Status: proposal (2026-11-26), revised after two rounds of adversarial
review (see "Review log" at the end). Scope: every optimization that keeps
the interpreter for user-supplied Perl (`-if`, `${tag;expr}`,
`-api Filter=`, `.fmt` expressions, `~/.ExifTool_config`). Churn is
accepted: the plan picks the proper design at each step, including where it
changes project rules (PORTING.md rules 1 and 5, ARCHITECTURE.md §2–§3) or
the public API.

What does not change:
- The output is Perl ExifTool's. The judges (`run_suite.sh`,
  `compare_images.sh`, `compare_cli.py`) pass at the end of every phase.
- ExifTool's code is followed line by line, either by hand ports
  (PORTING.md rule 1) or by a compiler; decision D1 picks which. Speed comes
  from the runtime, the data model and the compiler, never from
  restructuring ExifTool's logic.
- Generated code is never patched by hand. A wrong output is a generator,
  compiler or runtime bug, fixed at the source.
- **Every phase after 0 is gated.** It starts only if the measurements
  recorded before it show that the cost it removes is worth its work. The
  order below is the order if all are justified.

## Where things stand

Counts are for 13.60 (`target/scratch/et1360/lib`, identical to commit
98040931 of `../exiftool`) unless stated otherwise.

- **Named subs**: all 1,220 of 13.60's are ported by hand as natives. On
  13.64 `port_status.py` reports 1220/1228; the 8 new subs come with the
  13.61–13.64 upgrade. Hand-written port code: about 146k lines
  (`src/modules` 128.6k, `src/cli` 9.6k, `src/api` 8.0k).
- **Table code**: `docs/port/uniq.txt` inventories 3,420 distinct strings
  of 14 kinds: Condition 1128, ValueConv 691, RawConv 513, PrintConv 445,
  ValueConvInv 327, PrintConvInv 159, PrintConv[] 45, Hook 39, RawConvInv
  30, WriteCheck 13, ValueConv[]/ValueConvInv[]/PrintConvInv[] 8 each,
  DelCheck 6. Not inventoried: the SubDirectory and binary-data strings
  (Start, Base, OffsetPt, Validate, IsOffset, ChangeBase, WrongBase, Format
  with `$val{}`). By regex, about 490 of the 3,420 call subs or methods and
  about 270 write to `$self` (no script yet; phase 0 adds one).
- **Code built at run time** that no table holds: ProcessBinaryData evals
  a count cut from the Format string (`ExifTool.pm:10042`, `eval $count`),
  CanonCustom evals `$1` (`CanonCustom.pm:1405`), Shift builds its call
  (`Shift.pl:46`).
- **Perl's own string evals** outside the tables: `eval "require $module"`
  (`ExifTool.pm:9011`), `eval "require Image::ExifTool::Lang::$newVal"`
  (`:2461`), `Charset.pm:106`, `Geolocation.pm:420`, `Shift.pl:46`. Each
  takes an `(eval N)` number in Perl.
- **182 anonymous subs** in `data/*.pld`, deparsed (`dump_module.pl:189`,
  `B::Deparse->new('-sC')`, no `-l`, so no file or line information) and
  compiled on first call through `eval_string` (`pld.rs:175`).
- **Eval sites**: about 95 calls to `eval_string`/`eval_site`/`eval_site_in`
  in `src/modules`, `src/cli`, `src/api`. The same table field is evaluated
  with different packages and variables at different sites: `Start` with no
  variables in `canon_raw.rs:284` and `dng.rs:397`, with
  `$valuePtr`/`$dataPt` in `jpeg2000.rs:698`. Code runs as
  `Image::ExifTool::Exif` (`exif.rs:1499`), `Image::ExifTool`
  (`exiftool/part1.rs:1791`), or `Image::ExifTool::Canon` (`canon.rs:828`).
  The parse cache is keyed by package (`eval.rs:1386`).
- **Helper snippets**: about 150–170 more `eval_string` calls run short
  Perl for builtins a native can't call directly. They go through
  `random_access::perl_eval`/`perl_eval1`, `snippet`/`snippet1`,
  `perl_snippet` (`part1.rs:188`, `writer_a.rs:243`), `call_aliased`/
  `method_aliased` (`exif.rs:48`/`:1481`, `xmp.rs:396`), `perl_run`
  (`mac_os.rs`), `perl_expr` (`plot.rs:69`), and inline sites (`nikon.rs:100`
  `chr`, `ligo_gps.rs:18`/`:33` `pos`, `quick_time_stream.rs:1389`
  `gmtime`, `pdf.rs:1506` `sub { }`, `html_dump.rs:162` `\*STDOUT`,
  `canon.rs:629` `$raf->Read`). Perl runs no eval at any of these places.
- **`(eval N)` is wrong today, observably.** `eval_string` bumps
  `eval_count` on every call, a compile error included (`eval.rs:1349`,
  `:1358`). The helper snippets and `anon_sub` therefore take numbers Perl
  never takes. `-p '${FileName;eval{die "x"};$_=$@}'` prints
  `x at (eval 276)` under Perl on `t/images/Canon.jpg` and `(eval 384)`
  under the port. Nikon.jpg gives 120 against 214, PDF.pdf 75 against 223.
  (Perl here is 13.64 and the port 13.60, but a gap of that size is not a
  version difference.) `__FILE__` inside a string eval gives
  `(eval 273)` in Perl and `(eval)` in the port.
- **Interpreter**: walks `interp::ast`, with the recent walker work
  (9d78ca4: hashbrown index, file-lexical cache, reused eval scopes;
  fb14a6f, d909624, e0cee59). Variables are looked up by name through
  chained `Scope`s (`eval.rs:296`). `eval_string` (`eval.rs:1319`) saves and
  restores package, last match, strict, location, warnings and locals, and
  sets `$@`.
- **Hashes**: `indexmap_lite::IndexMap` (`value.rs:612`): insertion-ordered,
  byte-keyed, scanned linearly up to 8 keys (`SMALL`, with a
  length-and-first-byte check inline), hashbrown index above, plus a
  `version` counter (the ReverseLookup memo) and a cached `ref_text`. A slot
  is `Option<(Rc<[u8]>, Value)>`, 40 bytes. Perl code copies the framework
  hashes (`my %copy = %$tagInfo` in QuickTime:10216 and DNG:151,
  `{ %$tagInfo, ... }` in Jpeg2000:1207, `OPTIONS` rebuilt at
  ExifTool.pm:2699) and builds keys at run time (FLIR:1347, `"Did$type"`,
  the reEntry restore at ExifTool.pm:3211). A scan finds about 580 distinct
  constant keys on `$self`/`$et`, 461 of them with a lowercase letter (the
  per-file members; ARCHITECTURE.md's 13.59 figure was 234).
- **Scalars**: `Value` is 24 bytes, with `Undef`, `Int`, `UInt`, `Num`,
  `Str`/`UStr` (`Rc<[u8]>`, a fat pointer), and six reference variants.
  `to_number` runs `grok_number` on every use, with no cache. Bitwise ops
  and magic `++` decide string-versus-number by variant (`is_string_operand`
  `eval.rs:4504`, `string_increment` `:4514`).
- **String identity**: `pos()` state is tagged with a `Weak` to the
  string's `Rc` (`PosTag`, `eval.rs:4311`/`:4326`) and keyed by storage
  address (`eval.rs:736`). The "isn't numeric" warn-once memory uses
  `Rc::ptr_eq` (`warnings.rs:270`). A known bug comes from this: after
  `$x=$t{a}; pos($x)=1; $x=$t{a}`, `pos($x)` is kept, where Perl resets it on
  assignment. `eval.rs:519` and `exiftool/part2.rs:2860` use `ptr_eq` only as
  a shortcut before comparing bytes.
- **Tables**: `data/*.pld` (11.8 MB; `Geolocation.pld` 3.46 MB) plus
  `data/index.rs` and `data/extra_langs.rs`, embedded with `include_bytes!`.
  A module's data is decoded when the module is required, with every global
  bound. The decoder copies every string and key (`Value::bytes(..)`,
  `.to_vec()`). Variables a config file set before loading are kept
  (`pld.rs:262–283`). The load-time calls run in order.
- **Build, packaging, threads**: release `lto = "fat"`, `codegen-units = 1`
  (about 744 s on one review machine). The crate is published (1.0.0); the
  packaged files compress to about 6.3 MB of crates.io's 10 MB limit.
  `Scope::new` and `eval_string` are public API, used by
  `fuzz/interp_programs.rs:47–62`. The interpreter is not `Send`: the API
  runs one per worker thread on an 8 MB stack (`engine.rs`, `WORKER_STACK`).
  CI installs Perl from apt (`ci.yml:310`).
- **Measured so far** (wall time, 5 runs, one review machine): `-ver`
  22–32 ms; a one-file read of `Canon.jpg` 44–60 ms. Startup is more than
  half of a one-file read. The share of interpretation is unknown.

## Target design

```
  ┌─ exiftool-rs-front (workspace crate, no deps) ──────────────────────┐
  │ lexer → parser → AST (own constants) → resolver → IR; grok_number;  │
  │ prototypes table                                                    │
  └───────────┬───────────────────────────────────────┬─────────────────┘
              │                                       │
  exiftool-rs (runtime)                    exiftool-rs-gen (workspace tool,
  ┌──────────────────────────────┐         no dependency on exiftool-rs or
  │ run-time evaluator over IR:  │         data/): reads data/*.pld as files,
  │ walker on ops, or closures   │         writes src/compiled/*.rs
  │ (phase 4, if gated in)       │                   │
  │ runtime ops: one             │<── generated code calls the same ops
  │ implementation of each Perl  │
  │ operation's semantics        │
  │ thin strings, .pld zero-copy │
  └──────────────────────────────┘
```

Decisions:

1. **One front end, one set of ops, a compiler for the fixed Perl.**
   - The front end lives in `exiftool-rs-front`, a dependency-free
     workspace crate published next to `exiftool-rs`. It holds the lexer,
     parser, an AST with its own constant type, the resolver, the IR, the
     prototypes table and `grok_number`.
   - The runtime's semantics live once, in ops. The run-time evaluator is
     the existing walker rewritten on the resolved IR and the ops.
   - The generator (`exiftool-rs-gen`) compiles ExifTool's fixed Perl into
     Rust that calls the same ops. It depends on the front end only and
     reads `data/` as files, so the generator does not depend on the crate
     whose generated code it writes.
   - A closure backend for the run-time evaluator is not part of the base
     design. It is built only if, after codegen, the code that still runs
     interpreted is a measured cost (phase 4).
2. **Code is compiled per eval site.** A site is (package, variable
   signature, context). The eval-site inventory lists every site and which
   fields it evaluates. A compiled string is a set of functions, one per
   site that can evaluate it.
3. **Compiled code is found by the string's static address.** Table
   strings are static (decision 5), so a static registry maps (address,
   site) to the compiled function. Anything else goes through the run-time
   evaluator, with a per-`Interp` parse cache keyed by (site, content).
   That covers code built at run time (`eval $count`, `eval $1`),
   strings copied out of tables, and user Perl. The registry needs no
   `Send`: it holds plain `fn` pointers.
4. **Constant keys carry a precomputed hash.** Instead of an atom per
   entry, which would grow every slot from 40 to 48 bytes, a constant key
   is passed with its hash computed at build time
   (`get_h(b"Model", H_MODEL)`, a `const fn` of the hasher `Hash` uses).
   Optionally, constant keys use interned `Rc`s, so the linear scan can
   compare pointers first. Nothing changes in `Hash`'s storage, order,
   `version` or `ref_text`, and copies keep the speed because the hash
   travels with the call site, not the hash.
5. **Thin strings and zero-copy tables.**
   - `Value::Str`/`UStr` hold a thin pointer to a header (count and flags,
     length, numeric cache) followed by the bytes. `Value` stays at 24
     bytes and may shrink to 16; phase 6 measures.
   - A static flag marks headers that live in the embedded data and are
     never counted or freed. Their numeric cache is precomputed by the
     generator with the same `grok_number`, because the embedded data is
     read-only.
   - The `.pld` format gets a version 2 that stores strings as aligned
     header-plus-bytes records, so the decoder points into
     `include_bytes!` instead of copying. Tables stay `.pld`;
     ARCHITECTURE.md §4's "Rust static data" is dropped, because static
     Rust would cost build time and package size for the same savings.
   - `pos()` moves from the string to the scalar container and is reset on
     assignment, as Perl does. That fixes the known bug, and it means no
     state is keyed by string identity, which static strings would share
     between scalars. The warn-once memory gets an identity that every
     storage has (the header address).
6. **Dual-form scalars, within Perl's rules.** A shared string caches its
   number in its header on first numification. The cache never feeds the
   string-versus-number decisions (`is_string_operand`, `string_increment`,
   bitwise ops), and the "isn't numeric" warning fires at the same points.
   Number-to-text caching only if the profile shows `%.15g` as hot.
7. **`(eval N)` is Perl's.** Only what Perl runs as a string eval takes a
   number: table code at its eval sites, Perl's own string evals (the
   `require`s, Shift, `eval $count`, `eval $1`), and user Perl. Helper
   snippets and the compilation of anonymous subs take none. Compiled code
   takes the next number at the point where Perl's eval would run, by
   incrementing the same counter, so mixing it with interpreted code and
   user Perl keeps one sequence.

## Decision D1: hand-ported natives or compiled ExifTool subs

Once the generator exists, it can compile ExifTool's subs as well as the
table code.

For compiling:
- The output follows the Perl by construction, `pl::at` locations
  included.
- An upgrade becomes a regeneration instead of a hand port of each diff.
- One implementation of Perl's semantics instead of ~146k lines of hand
  calls to helpers.
- Type inference over the IR can do what a hand port doesn't.

For hand ports:
- They exist, pass every judge, and carry measured speed work: direct
  Get16u/Get32u reads, the GetGroup fast path, the ReverseLookup memo,
  keyed sorts.
- They are readable Rust, and the API facade and extra writers build on
  them.
- ExifTool's code uses far more of the language than the table code does
  (outside comments: 27 `goto`, ~179 `local` statements, 77 `sort {`, 35
  `wantarray`, 128 `eval {`).

How it is decided, at phase 3:
- **Experiment** on `GetValue`, `FoundTag`, `HandleTag`,
  `ProcessBinaryData` (ExifTool.pm), `ProcessExif` (Exif.pm), `WriteExif`
  (WriteExif.pl), and `GPS.pm` as the small reference.
- **Fair replacement**: the compiled sub replaces the hand port at its Rust
  path (a `cfg` swaps the module), so direct Rust calls such as
  `part1.rs:1681` `get_value(it, …)` reach it too, not only the
  `define_native` entry. The hand ports' caches (ReverseLookup memo, GetGroup
  fast path) become runtime features available to compiled code, or the
  experiment states that they are missing.
- **Criterion**: 0 differences on the judges and the function oracle,
  **and** compiled speed within a threshold fixed before the experiment
  (e.g. no worse than 10 % CPU per sub over the corpus), **and** a coverage
  estimate for the rest of the library (the share of its constructs the
  compiler handles). All three met → compile. Correctness met, speed not →
  investigate the gap in the ops and the compiler, then decide again; if
  the gap stays, hand ports.
- **Mixed outcome**: compile by default, and keep a hand port only where a
  measurement shows it faster and the gap can't be closed. The kept port
  carries the measurement in a comment.

## Invariants every phase keeps

1. **`(eval N)`**: Perl's sequence (decision 7).
2. **`$@`**: `""` on success, the error on die, set at the same points.
3. **Match state**: captures and `last_match` saved and restored at eval
   sites as now; code sees its caller's captures until it matches itself.
4. **Locations**: die and warn name `(eval N) line M` with M inside the
   string. Compiled subs and anonymous subs name their module's file and
   line (the dumps get `-l`).
5. **Warnings and strict** per site (string evals start without
   `use warnings` unless the site has it; deparsed subs without strict).
6. **Context**: `want` at each site; `wantarray` inside.
7. **Aliasing**: `$val`, `@val`, `%val`, `$self`, and `$_[0]` writes in Hooks
   reach the caller; element references stay (hash, key).
8. **`local`** on globals and hash elements, restored on every exit.
9. **File lexicals** (`runtime::file_scope`) bound as now.
10. **Identity**: one tagInfo per entry per process; shared PrintConv hashes
    shared; code refs compare as now; a code string is the same value the
    table always held.
11. **Hash behaviour**: insertion order (the judges pin
    `PERL_HASH_SEED=0`, `compare_cli.py:195`); delete then re-insert moves a
    key to the end; `Init`'s delete of keys matching `/[a-z]/`
    (ExifTool.pm:4333); `version` and `ref_text`.
12. **Scalar caches**: no observable difference between cached and
    uncached, warnings and string/number decisions included.
13. **Redefinition**: a sub redefined at run time (config file, user Perl)
    is the one called, also from compiled code. Checked with a global
    sub-definition generation counter, not a name lookup per call.
14. **Stack**: everything runs within the 8 MB worker stack.

## Phase 0: parity fixes, inventories, measurement

1. **Take the 13.61–13.64 upgrade** (UPGRADING.md), so every later phase
   runs on the release the port will follow.
2. **Fix `(eval N)` now.** It is a parity bug, independent of the plan.
   - Add a non-counting entry (`Interp::run_snippet`) that applies
     `eval_string`'s save and restore without touching `eval_count`, and
     route every helper snippet through it: the wrappers listed above and
     the inline sites. Each change is checked against the Perl source: the
     reviewers confirmed no eval in Perl at `pdf.rs:1506`,
     `html_dump.rs:162`, `canon.rs:629`, `nikon.rs:100`, `ligo_gps.rs`,
     `quick_time_stream.rs:1389` and the `IsFloat`/`ToFloat` calls.
   - Compile anonymous subs at module load or through `run_snippet`, so
     they take no number.
   - Keep the real ones counting: the four `require` sites, Shift,
     `eval $count`, `eval $1`, and all table eval sites.
   - Fix `__FILE__` inside a string eval to give `(eval N)`.
   - Add judge cases: `-p '${FileName;eval{die "x"};$_=$@}'` and
     `-p '${FileName;$_=__FILE__}'` on several test images (Canon, Nikon,
     PDF, a QuickTime, a write with `-tagsFromFile`). ExifTool's own warnings
     strip " at (eval" (`CleanWarning`, ExifTool.pm:2341), so only user Perl
     shows the number.
3. **Fix `pos()` on assignment** (the bug above), with a test, before the
   string work depends on it.
4. **Inventories**, each produced by a script in `scripts/`:
   - code strings, extended to the SubDirectory and binary-data kinds, with
     their module, and counts of the ones that call subs and write `$self`;
   - eval sites: package, variables in order, context, the fields each
     evaluates; crossed with the strings, plus the number of (site, string)
     pairs, which sizes the generated code;
   - Perl's own string evals and runtime-built code;
   - constant keys on the framework hashes (for decision 4).
5. **Measurement** (`PORT_PROFILE=file` plus a sampling profiler), in CPU
   time or instruction counts (`perf stat -e instructions`, or `valgrind
   --tool=callgrind` on Linux), not wall time: wall time varies about ±25 %
   between runs here. Two metrics, kept apart:
   - **startup**: `-ver`, and one tiny file;
   - **per-file work**: a corpus `-r` run minus startup, per format.
   Each is broken down by: walker (by eval site kind), `Scope::lookup`,
   `eval_string` bookkeeping, hash lookups (by hash size and key kind),
   `.pld` decode, regex compilation, number parsing and formatting, natives.
6. **Program gate**: record the share of per-file CPU spent interpreting
   (walker, lookups, eval bookkeeping), and of startup spent decoding. If
   interpreting caps the possible per-file gain under a threshold stated
   here (e.g. 15 %), stop before phase 1 and take only the phases whose own
   gates pass (5, 6, 9). Baselines are taken at HEAD, 9d78ca4 or later.

Exit: `(eval N)` and `pos()` fixes landed with their judge cases;
inventories and baselines committed; the program gate recorded.

## Phase 1: front-end crate, resolver, eval-site entry

1. **`exiftool-rs-front`** (workspace member, published): move the lexer,
   parser and AST. The AST gets its own constant type; the prototypes table
   and `grok_number` move too. The interpreter converts constants to
   `Value` when it loads the IR.
2. **Resolver**: assigns slots to `my` variables and site variables, marks
   closures' captures, and records per block whether it can `local`, match,
   `die`, call, write outside its frame, warn, or `use warnings`.
   Name-based lookup stays for run-time string evals that read outer
   lexicals, and for symbolic references.
3. **Site signatures and `run_site`**: one signature per site kind from the
   inventory. `Interp::run_site(site, code, args, want)` is the entry for
   table code and Perl's own string evals (counting), and `run_user` for user
   Perl (counting). `run_snippet` (phase 0) stays for helpers (not counting).
4. **Migrate every eval site** to these entries, with a name-to-slot shim so
   the walker can run resolved code from a scope built by name while sites
   move one at a time.
5. **IR**: the resolved tree lowered to explicit op calls, with static
   context resolved and constants folded.

Exit: every eval goes through `run_site`/`run_user`/`run_snippet`; the walker
runs resolved code; judges pass; CPU no worse than the baseline.

## Phase 2: runtime ops

1. Move the semantics out of `eval.rs`'s match arms into `ops::*` functions
   taking resolved operands; each arm becomes a call to its op. The walker
   keeps its recent optimisations (reused scopes, the file-lexical cache,
   capture matchers, simple patterns) as features of the ops or the frame.
2. The ops are the API the generator targets: stable signatures, documented,
   `#[inline]` where the profile says so.

Exit: judges pass; CPU no worse than the baseline.

## Phase 3: the generator, table code, budgets, D1

1. **`exiftool-rs-gen`** (workspace tool, depends only on
   `exiftool-rs-front`): reads `data/*.pld` and the inventories as files and
   writes `src/compiled/<Module>.rs`. It emits slot reads, `pl::at` before
   statements that can die, the `(eval N)` increment where Perl's eval runs,
   and calls to named subs guarded by the generation counter
   (invariant 13).
2. **Table code**: compile each (site, string) pair and the anonymous subs.
   The static registry maps (string address, site) to the function. In this
   phase the address comes from a table built at load. Once phase 6 makes
   table strings static, it comes from the string itself. A construct the
   generator can't emit leaves that pair to the run-time evaluator, and the
   generator lists it.
3. **Shadow gate** (`PORT_SHADOW=1`): at sites the resolver proves pure (no
   calls, no writes outside the frame, no I/O, no autovivifying reads), run
   the walker on copies first and then the compiled code for real. Snapshot
   and restore the global state the walker run touches (`eval_count`, the
   warn-once memory, the pos map, regex caches, `Hash` version counters),
   capture its warnings without calling `$SIG{__WARN__}`, and compare result,
   frame, `$@`, warnings and the counter. Impure sites are covered by the
   judges under `PORT_BACKEND=walk` and `=compiled`.
4. **Budgets**, fixed before the build: release build at most +30 %, the
   packaged size at most 9 MB, stack test passing. If over, move the
   generated code to published crates per module group, or exempt them from
   fat LTO with a per-package profile, and measure again.
5. **D1 experiment and decision**, as in the D1 section.
6. **Re-gate**: re-profile with the table code compiled. Record the share
   of per-file CPU still in the walker (uncompiled pairs, runtime-built code,
   user Perl in typical CLI use), in key lookups, in string handling, and of
   startup in decoding. These numbers gate phases 4, 5, 6 and 9.1.

Exit: table code compiled, both gates pass, budgets met, D1 decided, the
re-gate recorded.

## Phase 4: closure backend (only if the re-gate shows the walker's share is worth it)

1. Compile IR into `Rc<dyn Fn>` trees calling the ops, cached per `Interp` by
   (site, content).
2. Shadow it against the walker and run the judges under both.
3. If it is faster everywhere, delete the walker. If not, delete the closure
   backend. Never keep both.

## Phase 5: precomputed key hashes (if gated in)

1. Generated `H_*` constants from the key inventory, using a `const fn` of
   `Hash`'s hasher (which must be fixed-seed; check it, and make it so if
   not).
2. `get_h`/`set_h` on `Hash`, and optionally interned key `Rc`s compared by
   pointer first in the linear scan.
3. Generated code and ops use them for constant keys; hand ports that stay
   are migrated mechanically, with a checker in `scripts/` that flags a
   constant key without its hash.

Exit: judges pass; key-lookup CPU reduced by the amount the re-gate
predicted.

## Phase 6: thin strings and zero-copy `.pld` (if gated in)

1. **Thin string pointer** (decision 5), replacing `Rc<[u8]>` in
   `Value::Str`/`UStr`: header with count and flags, length and numeric
   cache, then the bytes. Measure `Value`'s size (aim: 16 bytes) and the
   memory of a corpus run. Port the 50 places that use the string `Rc`
   directly and the ~119 places that construct `Value::Str`/`UStr`.
2. **Identity**: move pos to the container (already reset on assignment
   since phase 0), and switch the warn-once memory to the header address.
   Test both with static strings shared by several scalars.
3. **`.pld` version 2**: the dump writes strings as aligned
   header-plus-bytes records with the static flag. `exiftool-rs-gen`
   precomputes their numeric caches with `grok_number`. The decoder points
   into the embedded data instead of copying. Load order, bindings,
   config-file variables and load-time calls stay as now.
4. **Code strings**: the registry of phase 3 now uses the static string's
   address directly.

Exit: judges pass; startup and memory measured against the baseline;
`.crate` within budget.

## Phase 7: compiled natives (only if D1 = compile)

1. Compile every named sub from the dumps' sources (13.6x, with file and
   line), module by module; each replaces the hand port at its Rust path and
   its `define_native` name.
2. Per module: judges, function oracle, shadow gate at pure call sites, and
   corpus CPU, compiled against hand-ported. When all pass, delete the hand
   port; keep it only under D1's mixed rule.
3. Compile the port's own Perl (`API_PL`, `load_mwg`), verified against a
   recording of the facade on the 194 images and the API examples.
4. PORTING.md: the method becomes "fix the compiler or the ops", and hand
   porting is the measured exception. `port_status.py` reports compiled,
   hand-ported and interpreted subs.

## Phase 8: helper snippets as direct Rust

The helpers no longer count since phase 0. Here, for speed and clarity,
those still used by hand ports become direct calls to the ops: `chr`, `pos`,
`gmtime` (`gmtime_list` on `interp::time::broken_down`), `print`/`close`
on Perl handles, method calls that write their arguments (`pl::method_mut`),
`\*STDOUT` (`handle_of_name`), the no-op `sub { }`, and calls by name
(`pl::call`/`pl::method`). Under D1 = compile most of them disappear with
the hand ports.

Perl's real string evals are not touched: the four `require`s, Shift,
`eval $count` and `eval $1` stay evals through `run_site`.
`runtime::require` returns `ER<()>`, so it can't stand in for
`eval "require ..."` anyway.

Exit: every remaining `run_snippet` call has a comment naming why the
builtin can't be called directly.

## Phase 9: runtime, re-profiled

1. **Dual-form scalars** (decision 6), if the re-gate shows numification
   as a cost. A test numifies every distinct table string and every value
   from the test images, cached and uncached, and compares numbers and
   warnings; the bitwise and `++` tests run with warm caches.
2. **The boundary**: generated code calls natives directly when the
   generation counter says nothing was redefined, skipping argument
   re-packing where signatures allow.
3. **Type inference** in the generator: values known to be numbers, or
   known not to be references, skip the checks in the ops.
4. **Re-profile** and take the next hot spots in the ops and helpers. If `Rc`
   traffic dominates, evaluate arena allocation with tracing collection
   (ExifTool has no destructors or `weaken`; `DESTROY` appears only as a
   string compare at ExifTool.pm:5571). Decide on numbers.
5. **D1 speed re-check** with the phase 3 benchmark, after type inference.

## Phase 10: upgrades, CI, API, docs

- **Upgrades**: two steps.
  - The Perl dump (`dump_all.sh`) runs locally with a pinned Perl version,
    recorded in the dumps' header; deparse output depends on it.
  - The Rust generation (`exiftool-rs-gen`) runs from `data/`.
  UPGRADING.md gets both steps and the checks: no new uncompiled hot
  (site, string); the key inventory covers the hot constant keys; under
  D1 = compile, every changed sub compiles and passes the oracle.
- **CI**: rerun `exiftool-rs-gen` and fail on a diff in `src/compiled/`
  (Rust only, no Perl in that job). Run the judges under `=compiled` on
  every platform and one job under `=walk`, the shadow gate on the test
  images, the stack test, the Windows type-check, and the packaged-size
  check.
- **Public API and fuzz**: `Scope::new`/`eval_string` change. Keep
  compatibility wrappers over `run_user`, or release 2.0.0 with the change
  documented. Migrate `fuzz/interp_programs.rs`, and add a fuzz target
  that compares the walker and compiled code on generated Perl.
- **Docs**:
  - ARCHITECTURE.md §2 (precomputed key hashes instead of a typed struct),
    §3 (front end, ops, generator, per-site compilation, `(eval N)` rules,
    D1's outcome), §4 (`.pld` v2 zero-copy, generated code in
    `src/compiled/`), §6 (shadow gate, judges under both modes).
  - PORTING.md rule 1 (as D1 decides), rule 5, `run_site`/`run_user`/
    `run_snippet`, the helper table.
  - CLAUDE.md: the workspace crates, `src/compiled/` as generated, the
    generator command, the switches.
- **Timing page** (`timing_report.py`): CPU per format with `=walk` and
  `=compiled`.

## Order and dependencies

```
0 (eval N) and pos fixes, inventories, measurement, program gate
└─> 1 front-end crate, resolver, run_site migration
    └─> 2 runtime ops
        └─> 3 generator, table code, shadow gate, budgets, D1, re-gate
            ├─> 4 closure backend            (if re-gate: walker share)
            ├─> 5 key hashes                 (if re-gate: lookups)
            ├─> 6 thin strings, .pld v2      (if re-gate: strings, startup)
            ├─> 7 compiled natives           (if D1 = compile; after 5 and 6 if they run)
            ├─> 8 helper snippets as Rust    (hand ports that stay)
            └─> 9 caches, boundary, type inference, re-profile, D1 re-check
10 CI, API, docs: updated in each phase, finished last
```

- 4, 5, 6 and 8 are independent of each other.
- 7 runs after 5 and 6 (when they run), so compiled subs use key hashes and
  thin strings from the start.
- 9.1 needs 6.1 (the header holds the cache).
- If the program gate (0.6) fails, the plan reduces to 0, then 5, 6 and 9
  on their own gates, with 6.3 needing only a small Rust step to precompute
  numbers.

## Risks

- **Compiled against interpreted.** They share the front end and the ops.
  The shadow gate covers pure sites and the judges in both modes cover the
  rest. A pair that differs goes back to the walker until fixed.
- **Impure code is checked only by the judges**: about 490 strings that
  call and 270 that write `$self`. Keep the corpus broad (`fetch_corpus.sh`).
- **Inventory gaps**: a missed site or a runtime-built string falls back to
  the walker, slower but correct. The coverage report shows it.
- **`(eval N)` regressions**: a missed increment, or an extra one, shifts
  every later number. The judge cases of phase 0.2 pin the sequence on
  several paths; extend them when a phase touches an eval path.
- **D1 = compile is a large compiler**: module by module, a hand port
  deleted only after its replacement passes everything, hand ports kept in
  git history.
- **Thin strings**: a custom pointer type with `unsafe`. Fuzz it (the
  existing fuzz workspace), run Miri on its unit tests, and audit every
  former `Rc<[u8]>` use.
- **Build time and package size**: budgets in phase 3, checked in 6 and 7 and
  in CI.
- **Gains smaller than the work**: the gates exist for this. A phase that
  fails its gate is dropped, and the measurement is recorded here.

## Review log

**Round 1** (fact-check and design attack of the second version):
- The front end can't share a crate with `Value`, which embeds interpreter
  types.
- Code is compiled per site, not per string.
- Generated code can't be produced in `build.rs`.
- Shapes don't survive Perl's hash copies.
- Offline replay can't reproduce its inputs.
- Budgets replace "split by module" under `codegen-units = 1`.
- The D1 experiment moved to the core subs.
- Tables are materialised per module.
- `run_site` moved into phase 1.
- Fact corrections: 1,220 subs, ~146k lines, the inventory gaps.

**Round 2** (fact-check and design attack of the third version):
- **Blocker**: phase 9 would have replaced Perl's real string evals (the
  `require`s, Shift), breaking `(eval N)`. Those evals now stay counting,
  and only helpers stop counting.
- **Blocker**: nothing gated the evaluator and compiler phases. A program
  gate (0.6) and a re-gate after codegen (3.6) were added.
- **Much larger than stated**: the `(eval N)` divergence. About 150–170
  helper snippets plus `anon_sub` bump the counter. Verified as observable
  (`(eval 384)` against Perl's 276), and moved to phase 0 as a parity fix,
  with `__FILE__`.
- **Atoms dropped**: they grow every slot by 8 bytes and add a probe to
  every runtime-key lookup. Replaced by precomputed key hashes at call
  sites.
- **`PerlStr` dropped**: a three-storage enum grows `Value` to 32 bytes.
  Replaced by a thin header pointer.
- **Static Rust tables dropped**: replaced by zero-copy `.pld` v2, which
  gives the same allocation savings without the build-time and size cost.
- **The generator cycle**: the generator is a separate tool with no
  dependency on the crate or `data/`. The CI diff check is Rust-only, and
  the Perl dump runs with a pinned Perl version.
- **Runtime-built code** (`eval $count`, `eval $1`) and copies go through a
  per-`Interp` cache, and the static registry is keyed by address.
- **The closure backend**: no longer assumed; gated after codegen, and one
  run-time evaluator is kept, never two.
- **D1**: a speed threshold and coverage estimate replace an always-yes
  criterion; the compiled subs replace hand ports at their Rust path.
- **Measurement**: CPU or instruction counts instead of noisy wall time;
  startup and per-file work kept apart.
- **Shadow gate**: global state is snapshotted, and warnings are captured
  without the handler.
- **`pos()`**: the existing reset-on-assignment bug is fixed first, and pos
  moves to the container.
- **Smaller additions**: the generation counter for redefinition checks, the
  stack-depth invariant.
- **Fact corrections**: 13.60 line numbers (Jpeg2000:1207,
  QuickTime:10216, ExifTool.pm:2461/9011/3211), about 580 keys (461
  lowercase), construct counts outside comments, `runtime::require`'s
  return type, `data/index.rs` and `data/extra_langs.rs`.
