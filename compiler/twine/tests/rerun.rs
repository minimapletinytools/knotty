//! `Rerun` gives every revision of a program the results of a new session.
use knot_checker::check::{check_library_program, check_program};
use knot_core::{GlobalName, Program};
use std::sync::Arc;
use twine::{
    CapturedIo, Limits, NewSession, Outcome, Rerun, RerunReport, Session, ValueView,
};

fn tip() -> GlobalName {
    GlobalName {
        module: vec!["Test".into()],
        name: "tip".into(),
    }
}
fn build(source: &str) -> Arc<Program> {
    let source = format!("module Test where\n{source}");
    let ast = knot_syntax::parse(&source).unwrap();
    let canonical = knot_canonical::canonicalize_module(&ast, None).unwrap();
    let user = check_program(&canonical).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    Arc::new(knot_core::lower(&[
        check_library_program("Prelude").unwrap(),
        user,
    ]))
}
/// False under the `incremental` feature: `Session::advance` refuses every
/// step there, so `Rerun` always starts a new session.
const KEEPS: bool = !cfg!(feature = "incremental");
/// False under the `incremental` and `compact-captures` features:
/// `Session::collect` frees nothing there, so a `Rerun` starts a new session
/// when its heap is full.
const COLLECTS: bool = !cfg!(any(feature = "incremental", feature = "compact-captures"));
/// Check what a report says about kept values, where `Rerun` keeps values.
macro_rules! kept {
    ($($check:tt)*) => {
        if KEEPS {
            assert!($($check)*);
        }
    };
}
type Run = (Result<(), Outcome>, Vec<String>);
fn fresh(program: &Arc<Program>, input: &[&str]) -> (Run, u64) {
    let mut io = CapturedIo {
        input: input.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    let mut session = Session::new(program.clone(), Limits::default());
    let result = session.run(&tip(), &mut io);
    ((result, io.output), session.stats().steps)
}
/// Run `source` through `rerun` and in a new session, check that both give
/// the same outcome and output, and return the report and the steps of the
/// new session.
fn same(rerun: &mut Rerun, source: &str, input: &[&str]) -> (RerunReport, u64) {
    let program = build(source);
    let mut io = CapturedIo {
        input: input.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    let result = rerun.run(&program, &tip(), &mut io);
    let (expected, steps) = fresh(&program, input);
    assert_eq!((result, io.output), expected, "{source}");
    // `Rerun` hides an error of the kept session by running again. The kept
    // session must fail only where a new session fails.
    assert!(!rerun.report().retried || expected.0.is_err(), "{source}");
    (rerun.report(), steps)
}

const SUM: &str = "
total :: Int -> Int -> Int
total n acc = if n == 0 then acc else total (n - 1) (acc + n)
";

#[test]
fn a_changed_literal_evaluates_only_the_globals_that_read_it() {
    let source = |width: &str| {
        format!(
            "{SUM}
width :: Int
width = {width}
doubled :: Int
doubled = width * 2
heavy :: Int
heavy = total 2000 0
unused :: Int
unused = error \"never forced\"
tip :: IO Unit
tip = putStrLn (show (doubled + heavy))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    let (first, _) = same(&mut rerun, &source("3"), &[]);
    kept!(!first.kept_values);
    let (second, full) = same(&mut rerun, &source("40"), &[]);
    kept!(second.kept_values && !second.retried, "{second:?}");
    kept!((second.changed, second.affected) == (1, 3), "{second:?}");
    kept!(second.steps * 10 < full, "{} of {full}", second.steps);
    // The same revision again has nothing to evaluate but the action.
    let (third, _) = same(&mut rerun, &source("40"), &[]);
    kept!(third.kept_values && third.affected == 0, "{third:?}");
}

#[test]
fn a_changed_function_body_affects_its_callers_and_may_change_size() {
    let source = |body: &str| {
        format!(
            "{SUM}
scale :: Int -> Int
scale n = {body}
heavy :: Int
heavy = total 2000 0
sizes :: List Int
sizes = map scale [1, 2, 3]
tip :: IO Unit
tip = putStrLn (show sizes <> show heavy)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("n * 2"), &[]);
    let (report, full) = same(&mut rerun, &source("let k = n + 1 in k * k * 3"), &[]);
    kept!(report.kept_values, "{report:?}");
    kept!((report.changed, report.affected) == (1, 3), "{report:?}");
    kept!(report.steps * 5 < full, "{} of {full}", report.steps);
    let (report, _) = same(&mut rerun, &source("n"), &[]);
    kept!(report.kept_values, "{report:?}");
}

#[test]
fn an_affected_global_that_now_fails_reports_the_error_of_a_new_session() {
    let source = |divisor: &str| {
        format!(
            "
-- A comment whose length moves the definitions below it: {divisor}
divisor :: Int
divisor = {divisor}
kept :: Int
kept = 7
tip :: IO Unit
tip = putStrLn (show kept) >>= \\_ -> putStrLn (show (case divisor of
    0 -> error \"no divisor\"
    n -> kept + n))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("2"), &[]);
    // The first line is written once although the run that kept values
    // wrote it before it failed.
    let (report, _) = same(&mut rerun, &source("0"), &[]);
    kept!(report.retried && !report.kept_values, "{report:?}");
    let (report, _) = same(&mut rerun, &source("12345"), &[]);
    kept!(report.kept_values && !report.retried, "{report:?}");
}

#[test]
fn input_read_before_a_failure_is_read_once() {
    let source = |limit: &str| {
        format!(
            "
limit :: Int
limit = {limit}
tip :: IO Unit
tip = getLine >>= \\line -> putStrLn (if limit > 1 then error \"too large\" else line)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("1"), &["first", "second"]);
    let (report, _) = same(&mut rerun, &source("2"), &["first", "second"]);
    kept!(report.retried, "{report:?}");
}

#[test]
fn a_revision_after_a_failing_one_is_evaluated_once_while_it_fails() {
    let source = |divisor: &str, shift: &str| {
        format!(
            "
divisor :: Int
divisor = {divisor}
shift :: Int
shift = {shift}
tip :: IO Unit
tip = getLine >>= \\line -> putStrLn line >>= \\_ -> putStrLn (show (quot 100 divisor + shift))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("2", "0"), &["a"]);
    // The first failing revision runs in the kept session and then in a
    // default session.
    let (report, _) = same(&mut rerun, &source("0", "0"), &["a"]);
    kept!(report.retried && !report.default_first, "{report:?}");
    // The next two fail too, and each runs in one default session.
    for shift in ["1", "2"] {
        let (report, _) = same(&mut rerun, &source("0", shift), &["a"]);
        assert!(!report.retried && !report.kept_values, "{report:?}");
        assert!(report.default_first, "{report:?}");
        assert_eq!(report.new_session, Some(NewSession::Failing));
    }
    // The revision that works again runs in a default session and then in
    // the kept session, which still holds the values from before the
    // failures.
    let (report, _) = same(&mut rerun, &source("5", "2"), &["a"]);
    assert!(report.default_first && !report.retried, "{report:?}");
    kept!(report.kept_values, "{report:?}");
    let (report, _) = same(&mut rerun, &source("5", "3"), &["a"]);
    assert!(!report.default_first, "{report:?}");
    kept!(report.kept_values && report.affected == 2, "{report:?}");
}

#[test]
fn values_read_after_a_failing_revision_are_those_of_that_revision() {
    let source = |divisor: &str, other: &str| {
        format!(
            "
divisor :: Int
divisor = {divisor}
other :: Int
other = {other}
val :: Int
val = quot 100 divisor
"
        )
    };
    let name = |name: &str| GlobalName {
        module: vec!["Test".into()],
        name: name.into(),
    };
    let literal = |rerun: &mut Rerun, program: &Arc<Program>| {
        let value = rerun.evaluate(program, &name("other")).unwrap();
        match rerun.read_values().unwrap().view(value) {
            Ok(ValueView::Literal(literal)) => format!("{literal:?}"),
            _ => panic!("not a literal"),
        }
    };
    let mut rerun = Rerun::new(Limits::default());
    rerun.evaluate(&build(&source("2", "1")), &name("val")).unwrap();
    for other in ["2", "3", "4"] {
        let program = build(&source("0", other));
        let failed = rerun.evaluate(&program, &name("val"));
        assert!(matches!(failed, Err(Outcome::Runtime(_))), "{failed:?}");
        // `other` does not fail. Reading it needs a session that holds this
        // revision, whichever session reported the error.
        assert!(literal(&mut rerun, &program).contains(other));
    }
}

#[test]
fn a_default_session_that_replaced_the_kept_one_gives_way_to_a_sharing_session() {
    let source = |count: usize, last: usize| {
        format!(
            "
count :: Int
count = {count}
square :: Int -> Int
square x = x * x
tip :: IO Unit
tip = putStrLn (show (sum (map square (intRange 1 1 count))) <> show (map square [1, 2, {last}]))
"
        )
    };
    let entries = |count: usize| {
        let mut session = Session::new(build(&source(count, 3)), Limits::default());
        session.run(&tip(), &mut CapturedIo::default()).unwrap();
        session.heap_entries()
    };
    // The second revision fits in a new session and not on top of what the
    // first left in the kept session, and the kept session is too small to
    // be collected before the run.
    let (small, large) = (entries(10), entries(4000));
    assert!(large > small * 3);
    let limits = Limits {
        heap_entries: large + 16,
        ..Limits::default()
    };
    let mut rerun = Rerun::new(limits);
    let run = |rerun: &mut Rerun, count: usize, last: usize| {
        let program = build(&source(count, last));
        let mut io = CapturedIo::default();
        rerun.run(&program, &tip(), &mut io).unwrap();
        let mut expected = CapturedIo::default();
        Session::new(program.clone(), Limits::default())
            .run(&tip(), &mut expected)
            .unwrap();
        assert_eq!(io.output, expected.output);
        rerun.report()
    };
    run(&mut rerun, 10, 3);
    let report = run(&mut rerun, 4000, 3);
    if !KEEPS {
        return;
    }
    assert!(report.retried && !report.kept_values, "{report:?}");
    // The default session of the retry shares nothing, so the next revision
    // starts a session that does.
    let report = run(&mut rerun, 10, 3);
    assert_eq!(report.new_session, Some(NewSession::Unshared), "{report:?}");
    let report = run(&mut rerun, 10, 4);
    assert!(report.kept_values && report.row_hits > 0, "{report:?}");
}

#[test]
fn a_step_that_affects_a_global_ends_the_handles() {
    let source = |k: &str| {
        format!(
            "
k :: Int
k = {k}
val :: List Int
val = map (\\n -> n + k) [1, 2, 3]
"
        )
    };
    let val = GlobalName {
        module: vec!["Test".into()],
        name: "val".into(),
    };
    let mut rerun = Rerun::new(Limits::default());
    let first = build(&source("1"));
    let old = rerun.evaluate(&first, &val).unwrap();
    {
        // Force the head and leave the tail unevaluated.
        let mut reader = rerun.read_values().unwrap();
        let fields = reader.children(old, 0, 2).unwrap();
        reader.force(fields[0].handle).unwrap();
    }
    // The same program again affects nothing and keeps the handle.
    let again = rerun.evaluate(&first, &val).unwrap();
    kept!(rerun.read_values().unwrap().view(old).is_ok());
    assert!(rerun.read_values().unwrap().view(again).is_ok());
    // After `k` changes, the old list would read as `[2, 102, 103]`.
    let new = rerun.evaluate(&build(&source("100")), &val).unwrap();
    let reader = rerun.read_values().unwrap();
    assert!(matches!(reader.view(old), Err(Outcome::ForeignValue)));
    assert!(matches!(reader.children(old, 0, 2), Err(Outcome::ForeignValue)));
    assert!(reader.view(new).is_ok());
}

#[test]
fn a_new_or_removed_definition_runs_from_scratch() {
    let base = "
a :: Int
a = 1
tip :: IO Unit
tip = putStrLn (show a)
";
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, base, &[]);
    let (report, _) = same(&mut rerun, &format!("{base}b :: Int\nb = 2\n"), &[]);
    assert!(!report.kept_values, "{report:?}");
    let (report, _) = same(&mut rerun, base, &[]);
    assert!(!report.kept_values, "{report:?}");
}

#[test]
fn a_long_sequence_of_edits_matches_a_new_session_at_every_step() {
    let source = |n: usize| {
        let body = (0..n % 5).fold("x".to_owned(), |body, k| format!("({body} + {k})"));
        format!(
            "{SUM}
step :: Int -> Int
step x = {body}
seed :: Int
seed = {n}
values :: List Int
values = map step [seed, seed + 1, total 50 0]
shared :: List Int
shared = map (\\x -> x * 2) [1, 2, 3]
tip :: IO Unit
tip = putStrLn (show values <> show shared <> show {})
",
            n / 3
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    let (mut kept, mut freed) = (0, 0);
    for n in 0..60 {
        let (report, _) = same(&mut rerun, &source(n), &[]);
        kept += report.kept_values as usize;
        freed += report.freed;
    }
    // Every run after the first stays in the first session, because `Rerun`
    // collects the values of the earlier revisions.
    assert!(!COLLECTS || (kept == 59 && freed > 0), "{kept} kept, {freed} freed");
}

/// A function that takes about 9 steps for each unit of its argument.
const HEAVY: &str = "
heavy :: Int -> Int
heavy n = total n 0
";

#[test]
fn a_changed_element_of_a_list_evaluates_that_element() {
    let source = |last: &str| {
        format!(
            "{SUM}{HEAVY}
items :: List Int
items = [heavy 1000, heavy 1001, heavy 1002, {last}]
tip :: IO Unit
tip = putStrLn (show items)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("heavy 3"), &[]);
    let (report, full) = same(&mut rerun, &source("heavy 4"), &[]);
    kept!(report.kept_values && report.changed == 1, "{report:?}");
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
    // The step appends the path from the root of `items` to the literal.
    kept!(report.appended < 12 && report.matched == 0, "{report:?}");
    let (report, full) = same(&mut rerun, &source("heavy 1003 + heavy 5"), &[]);
    kept!(report.steps * 2 < full, "{} of {full}", report.steps);
}

#[test]
fn an_inserted_or_removed_element_keeps_the_other_elements() {
    let source = |items: &str| {
        format!(
            "{SUM}{HEAVY}
items :: List Int
items = [{items}]
tip :: IO Unit
tip = putStrLn (show items)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("heavy 1000, heavy 1001, heavy 1002"), &[]);
    // The elements after the new one are at other places of the body.
    let (report, full) = same(&mut rerun, &source("heavy 1000, heavy 7, heavy 1001, heavy 1002"), &[]);
    // `heavy 1001` lines up with `heavy 7`, the first difference, and is
    // evaluated again. The rest of the list is found at its old place.
    kept!(report.kept_values && report.matched > 0, "{report:?}");
    kept!(report.steps * 3 < full, "{} of {full}", report.steps);
    let (report, full) = same(&mut rerun, &source("heavy 1001, heavy 1002"), &[]);
    kept!(report.steps * 3 < full, "{} of {full}", report.steps);
    let (report, full) = same(&mut rerun, &source("heavy 1002, heavy 1001, heavy 1002"), &[]);
    kept!(report.steps * 2 < full, "{} of {full}", report.steps);
    // An element that was dropped two revisions ago is evaluated again.
    let (report, full) = same(&mut rerun, &source("heavy 1000, heavy 1001"), &[]);
    kept!(report.steps * 20 > full, "{} of {full}", report.steps);
}

#[test]
fn an_unchanged_body_evaluates_only_what_names_an_affected_global() {
    let source = |scale: &str| {
        format!(
            "{SUM}{HEAVY}
scale :: Int
scale = {scale}
items :: List Int
items = [heavy 1000, heavy 1001 * scale, (\\k -> heavy (1002 + k) + k) 1, (\\k -> k * scale) 3]
tip :: IO Unit
tip = putStrLn (show items)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("2"), &[]);
    let (report, full) = same(&mut rerun, &source("3"), &[]);
    kept!(report.kept_values && report.changed == 1, "{report:?}");
    // `heavy 1001` is an argument of `*` and has a cell of its own. The
    // two expressions that name `scale` are evaluated again.
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
}

#[test]
fn a_new_body_that_holds_the_old_body_evaluates_it_in_a_cell_of_its_own() {
    let source = |body: &str| {
        format!(
            "{SUM}{HEAVY}
value :: Int
value = {body}
tip :: IO Unit
tip = putStrLn (show value)
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("heavy 1000 + heavy 3"), &[]);
    // The old body is found as a closed subexpression of the new one. Its
    // cell was the thunk of `value`, which now evaluates the new body.
    let (report, _) = same(&mut rerun, &source("(heavy 1000 + heavy 3) * (heavy 1000 + heavy 3)"), &[]);
    kept!(report.kept_values && report.matched > 0, "{report:?}");
    let (report, _) = same(&mut rerun, &source("heavy 1000 + heavy 3"), &[]);
    kept!(report.kept_values, "{report:?}");
}

#[test]
fn a_changed_function_body_keeps_its_locals_apart() {
    let source = |body: &str| {
        format!(
            "{SUM}
pick :: Int -> Int -> Int
pick = {body}
tip :: IO Unit
tip = putStrLn (show (map (pick 3) [0, 1, 2, 7]))
"
        )
    };
    let bodies = [
        "\\x y -> let z = x + y in if z == 3 then 0 else z * 2",
        "\\x y -> let z = x + y in if z == 3 then 1 else z * 2",
        "\\x y -> let z = x * y in if z == 3 then 1 else z * 2",
        "\\x y -> let z = x * y in if z == 3 then 1 else z * x",
        "\\a b -> let z = b * a in if z == 3 then 1 else z * a",
        // The old body is now inside a new one that binds the same names.
        "\\x y -> (\\a b -> let z = b * a in if z == 3 then 1 else z * a) (x + 1) (y + x)",
        "\\x y -> (\\a b -> let z = b * a in if z == 3 then 1 else z * a) (y + 1) (y + x)",
        "\\x y -> (\\a b -> let z = b * a in if z == 3 then 1 else z * a) (y + 1) ((\\a b -> b - a) y x)",
        "\\x y -> case (x, y) of (a, b) -> (\\x y -> let z = y * x in if z == 3 then 1 else z * x) b a",
        "\\x y -> let z = x + y in if z == 3 then 0 else z * 2",
    ];
    let mut rerun = Rerun::new(Limits::default());
    for body in bodies {
        let (report, _) = same(&mut rerun, &source(body), &[]);
        kept!(report.new_session != Some(NewSession::Error), "{body}: {report:?}");
    }
}

#[test]
fn a_map_over_a_list_with_one_changed_element_evaluates_one_row() {
    let source = |items: &str, extra: &str| {
        format!(
            "{SUM}{HEAVY}
items :: List Int
items = [{items}]
tip :: IO Unit
tip = putStrLn (show (map heavy items){extra})
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("1000, 1001, 1002, 3", ""), &[]);
    let (report, full) = same(&mut rerun, &source("1000, 1001, 1002, 4", ""), &[]);
    kept!(report.kept_values && report.row_hits >= 3, "{report:?}");
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
    // A changed element in the middle: the rows on both sides are kept.
    let (report, full) = same(&mut rerun, &source("1000, 7, 1002, 4", ""), &[]);
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
    // `tip` changed. Its new body maps the same function over the same list.
    let (report, full) = same(&mut rerun, &source("1000, 7, 1002, 4", " <> \"!\""), &[]);
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
}

#[test]
fn a_changed_child_renders_its_group_again_and_not_its_siblings() {
    let source = |leaf: &str, label: &str| {
        format!(
            "{SUM}{HEAVY}
data Shape = Leaf Int | Group (List Shape)
render :: Shape -> String
render shape =
    case shape of
        Leaf n -> \"{label}\" <> show (heavy n)
        Group shapes -> \"(\" <> unwords (map render shapes) <> \")\"
drawing :: List Shape
drawing = [Group [Leaf 1000, Leaf {leaf}], Group [Leaf 1001, Group [Leaf 1002]], Leaf 1003]
tip :: IO Unit
tip = putStrLn (unwords (map render drawing))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("1", ""), &[]);
    // The first group is rendered again. Its first child, the second group
    // and the last leaf are not.
    let (report, full) = same(&mut rerun, &source("2", ""), &[]);
    kept!(report.kept_values && report.row_hits >= 3, "{report:?}");
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
    // `render` changed, so every row is rendered again.
    let (report, full) = same(&mut rerun, &source("2", "leaf "), &[]);
    kept!(report.kept_values, "{report:?}");
    kept!(report.steps * 2 > full, "{} of {full}", report.steps);
}

#[test]
fn a_row_is_kept_only_while_its_function_reads_nothing_that_changed() {
    let source = |k: &str, item: &str| {
        format!(
            "{SUM}{HEAVY}
k :: Int
k = {k}
items :: List Int
items = [1000, 1001, {item}]
add :: Int -> Int -> Int
add a b = heavy (b + a)
tip :: IO Unit
tip = putStrLn (show (map (\\n -> heavy (n + k + 10)) items) <> show (map (add k) items) <> show (map (add 5) items))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("1", "2"), &[]);
    // Two of the three maps apply a function that reads `k`: a lambda that
    // names it and a partial application to it. Only `map (add 5) items`
    // keeps its rows.
    let (report, full) = same(&mut rerun, &source("2", "2"), &[]);
    kept!(report.kept_values, "{report:?}");
    kept!(report.steps * 3 > full && report.steps * 10 < full * 6, "{} of {full}", report.steps);
    // An element changed: every map keeps two of its three rows.
    let (report, full) = same(&mut rerun, &source("2", "3"), &[]);
    kept!(report.steps * 10 < full, "{} of {full}", report.steps);
}

#[test]
fn a_function_that_runs_again_makes_its_closures_and_their_rows_again() {
    let source = |item: &str| {
        format!(
            "{SUM}{HEAVY}
items :: List Int
items = [1000, 1001, {item}]
through :: Int -> List Int
through s = map (\\n -> heavy n * s) items
tip :: IO Unit
tip = putStrLn (show (through 2))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("2"), &[]);
    // `through` reads `items`, so `through 2` runs again and makes a new
    // closure for its lambda. A row belongs to the cell of its function, so
    // no row of the old closure is found.
    let (report, _) = same(&mut rerun, &source("3"), &[]);
    kept!(report.kept_values && report.row_hits == 0, "{report:?}");
}

#[test]
fn a_kept_row_that_was_never_forced_stays_unforced() {
    let source = |first: &str| {
        format!(
            "{SUM}{HEAVY}
items :: List Int
items = [{first}, 1001, 0 - 1]
check :: Int -> Int
check n = if n < 0 then error \"negative\" else heavy n
tip :: IO Unit
tip = putStrLn (show (take 2 (map check items)))
"
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    same(&mut rerun, &source("1000"), &[]);
    let (report, full) = same(&mut rerun, &source("7"), &[]);
    kept!(report.kept_values && !report.retried, "{report:?}");
    kept!(report.steps * 20 < full, "{} of {full}", report.steps);
}

#[test]
fn a_collection_keeps_the_values_and_ends_the_handles() {
    let program = build(
        "
squares :: List Int
squares = map (\\x -> x * x) [1, 2, 3, 4]
unused :: Int
unused = error \"never forced\"
tip :: IO Unit
tip = putStrLn (show squares) >>= \\_ -> putStrLn (show (length squares))
",
    );
    let name = |name: &str| GlobalName {
        module: vec!["Test".into()],
        name: name.into(),
    };
    let mut session = Session::new(program.clone(), Limits::default());
    let mut first = CapturedIo::default();
    session.run(&tip(), &mut first).unwrap();
    let handle = session.evaluate(&name("squares")).unwrap();
    let steps = session.stats().steps;
    let Some(collected) = session.collect() else {
        if COLLECTS {
            panic!("the session did not collect");
        }
        return;
    };
    assert_eq!(collected.kept, session.heap_entries());
    assert!(matches!(session.view(handle), Err(Outcome::ForeignValue)));
    // A second run finds every global evaluated and writes the same lines.
    let mut second = CapturedIo::default();
    session.run(&tip(), &mut second).unwrap();
    assert_eq!(first.output, second.output);
    assert!(session.stats().steps - steps < steps / 2);
    assert!(matches!(
        session.evaluate(&name("unused")),
        Err(Outcome::Runtime(_))
    ));
    // The second run left less to free than the first.
    let again = session.collect().unwrap();
    assert!(again.freed <= collected.freed, "{again:?} after {collected:?}");
}

#[test]
fn a_small_heap_limit_is_met_by_collecting() {
    let source = |n: usize| {
        format!(
            "{SUM}
count :: Int
count = {n}
tip :: IO Unit
tip = putStrLn (show (map (\\x -> total x 0) (intRange 1 1 (40 + count))))
"
        )
    };
    let fresh_entries = {
        let mut session = Session::new(build(&source(0)), Limits::default());
        session.run(&tip(), &mut CapturedIo::default()).unwrap();
        session.heap_entries()
    };
    // Room for three evaluations: without a collection the fourth revision
    // would need a new session.
    let limits = Limits {
        heap_entries: fresh_entries * 3,
        ..Limits::default()
    };
    let mut rerun = Rerun::new(limits);
    for n in 0..12 {
        let (report, _) = same(&mut rerun, &source(n), &[]);
        assert!(!COLLECTS || n == 0 || report.kept_values, "{n}: {report:?}");
    }
}

/// A generated program in the shape of a drawing: a list of records that a
/// function maps to shapes, a list of shapes written out with nested groups,
/// two constants that the shapes read, and a renderer.
#[derive(Clone)]
struct Scene {
    scale: i64,
    offset: i64,
    /// The `x`, `y` and `r` of each record of `dots`.
    dots: Vec<[i64; 3]>,
    extra: Vec<Item>,
    /// The text `render` writes before a circle.
    label: String,
    /// True if `render` multiplies a radius by `scale`.
    scaled: bool,
}
#[derive(Clone)]
enum Item {
    Circle([i64; 3]),
    Group(Vec<Item>),
    /// An element that raises an error when `render` reads it.
    Broken,
}
impl Item {
    fn source(&self) -> String {
        match self {
            Item::Circle([x, y, r]) => format!("Circle {x} {y} ({r} + offset - offset)"),
            Item::Group(items) => {
                let items: Vec<_> = items.iter().map(Item::source).collect();
                format!("Group [{}]", items.join(", "))
            }
            Item::Broken => "error \"broken shape\"".into(),
        }
    }
}
impl Scene {
    fn source(&self) -> String {
        let dots: Vec<_> = self
            .dots
            .iter()
            .map(|[x, y, r]| format!("Dot {{ x = {x}, y = {y}, r = {r} }}"))
            .collect();
        let extra: Vec<_> = self.extra.iter().map(Item::source).collect();
        let radius = if self.scaled { "r * scale" } else { "r" };
        format!(
            "
data Shape = Circle Int Int Int | Group (List Shape)
data Dot = Dot {{ x :: Int, y :: Int, r :: Int }}
scale :: Int
scale = {}
offset :: Int
offset = {}
dots :: List Dot
dots = [{}]
circles :: List Shape
circles = map (\\d -> Circle (d.x + offset) d.y d.r) dots
extra :: List Shape
extra = [{}]
render :: Shape -> String
render shape =
    case shape of
        Circle x y r -> \"{}\" <> show x <> \",\" <> show y <> \",\" <> show ({radius}) <> \";\"
        Group shapes -> \"(\" <> foldr (\\s rest -> s <> rest) \"\" (map render shapes) <> \")\"
drawing :: List Shape
drawing = circles <> [Group extra] <> extra
tip :: IO Unit
tip = putStrLn (show (length drawing)) >>= \\_ -> putStrLn (foldr (\\s rest -> s <> rest) \"\" (map render drawing))
",
            self.scale,
            self.offset,
            dots.join(", "),
            extra.join(", "),
            self.label,
        )
    }
}
/// A linear congruential generator: the test must make the same edits in
/// every run.
struct Random(u64);
impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % bound.max(1)
    }
    fn item(&mut self, depth: usize) -> Item {
        if depth < 2 && self.below(4) == 0 {
            let count = self.below(4);
            Item::Group((0..count).map(|_| self.item(depth + 1)).collect())
        } else {
            Item::Circle([self.below(90) as i64, self.below(90) as i64, 1 + self.below(9) as i64])
        }
    }
    /// Change one field of a circle in `item`, or replace an empty group or
    /// a broken element.
    fn edit_item(&mut self, item: &mut Item) {
        match item {
            Item::Group(items) if !items.is_empty() => {
                let at = self.below(items.len());
                self.edit_item(&mut items[at]);
            }
            Item::Circle(fields) => fields[self.below(3)] = self.below(90) as i64,
            _ => *item = self.item(1),
        }
    }
    /// Change one thing in `scene`.
    fn edit(&mut self, scene: &mut Scene) {
        // A broken element stays for one or two revisions.
        if self.below(2) == 0 {
            for item in &mut scene.extra {
                if matches!(item, Item::Broken) {
                    *item = self.item(1);
                }
            }
        }
        match self.below(16) {
            0 => scene.scale = 1 + self.below(5) as i64,
            1 => scene.offset = self.below(7) as i64,
            2 => scene.label = format!("c{}:", self.below(4)),
            3 => scene.scaled = !scene.scaled,
            4 => {
                let at = self.below(scene.dots.len() + 1);
                scene.dots.insert(at, [self.below(90) as i64, 0, 2]);
            }
            5 if scene.dots.len() > 1 => {
                scene.dots.remove(self.below(scene.dots.len()));
            }
            6 => {
                let at = self.below(scene.extra.len() + 1);
                let item = self.item(0);
                scene.extra.insert(at, item);
            }
            7 if scene.extra.len() > 1 => {
                scene.extra.remove(self.below(scene.extra.len()));
            }
            8 if !scene.extra.is_empty() => {
                let at = self.below(scene.extra.len());
                scene.extra[at] = Item::Broken;
            }
            9..=11 if !scene.extra.is_empty() => {
                let at = self.below(scene.extra.len());
                self.edit_item(&mut scene.extra[at]);
            }
            _ => {
                let at = self.below(scene.dots.len());
                scene.dots[at][self.below(3)] = 1 + self.below(90) as i64;
            }
        }
    }
}

#[test]
fn random_edits_of_a_generated_scene_match_a_new_session_at_every_step() {
    let (mut kept, mut failed, mut freed, mut rows) = (0, 0, 0, 0);
    for seed in 1..=4 {
        let mut random = Random(seed);
        let mut scene = Scene {
            scale: 2,
            offset: 3,
            dots: (0..12).map(|i| [i * 7, i * 3, 1 + i % 5]).collect(),
            extra: (0..6).map(|_| random.item(0)).collect(),
            label: "c:".into(),
            scaled: true,
        };
        let mut rerun = Rerun::new(Limits::default());
        same(&mut rerun, &scene.source(), &[]);
        for _ in 0..60 {
            random.edit(&mut scene);
            let (report, _) = same(&mut rerun, &scene.source(), &[]);
            kept += report.kept_values as usize;
            let error = matches!(
                report.new_session,
                Some(NewSession::Error | NewSession::Failing)
            );
            failed += error as usize;
            freed += report.freed;
            rows += report.row_hits;
            // Anything but an error leaves the run in the kept session.
            kept!(report.kept_values || error, "{report:?}");
        }
    }
    kept!(kept > 150 && failed > 0, "{kept} kept, {failed} failed");
    assert!(!COLLECTS || freed > 0);
    kept!(rows > 1000, "{rows} row hits");
}
