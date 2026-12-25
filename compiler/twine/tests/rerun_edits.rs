//! `Rerun` gives the results of a new default session after edits of
//! instances, annotations, shadowing parameters, type declarations, shared
//! rows, cyclic values and input, and when a caller reads part of a value.
use knot_checker::check::{check_library_program, check_program};
use knot_core::{GlobalName, Program};
use std::sync::Arc;
use twine::{
    CapturedIo, Limits, NewSession, Outcome, Rerun, Session, ValueHandle, ValueReader, ValueView,
};

/// False under the `incremental` feature: `Session::advance` refuses every
/// step there, so `Rerun` always starts a new session.
const KEEPS: bool = !cfg!(feature = "incremental");
/// False under the `incremental` and `compact-captures` features:
/// `Session::collect` frees nothing there.
const COLLECTS: bool = !cfg!(any(feature = "incremental", feature = "compact-captures"));

fn name(name: &str) -> GlobalName {
    GlobalName {
        module: vec!["Test".into()],
        name: name.into(),
    }
}
fn build(source: &str) -> Arc<Program> {
    let source = format!("module Test where\n{source}");
    let ast = knot_syntax::parse(&source).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let canonical = knot_canonical::canonicalize_module(&ast, None)
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let user = check_program(&canonical).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    Arc::new(knot_core::lower(&[
        check_library_program("Prelude").unwrap(),
        user,
    ]))
}
/// Run `tip` of `source` with the lines of `input` through `rerun` and in a
/// new default session, and check that both give the same outcome and
/// output and that the kept session failed only if the new session fails.
fn step(rerun: &mut Rerun, source: &str, input: &[&str]) {
    let program = build(source);
    let io = || CapturedIo {
        input: input.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    let mut got = io();
    let result = rerun.run(&program, &name("tip"), &mut got);
    let mut expected = io();
    let fresh = Session::new(program.clone(), Limits::default()).run(&name("tip"), &mut expected);
    let report = rerun.report();
    assert_eq!(
        (&result, &got.output),
        (&fresh, &expected.output),
        "{report:?}\n{source}"
    );
    assert!(!report.retried || fresh.is_err(), "{report:?}\n{source}");
}
/// Run every revision of `steps`, each with its input, through one `Rerun`.
fn sequence(steps: &[(&str, &[&str])]) {
    let mut rerun = Rerun::new(Limits::default());
    for (source, input) in steps {
        step(&mut rerun, source, input);
    }
}
/// Run `sources` in order through one `Rerun`, without input.
fn revisions(sources: &[String]) {
    let steps: Vec<(&str, &[&str])> = sources.iter().map(|s| (s.as_str(), &[][..])).collect();
    sequence(&steps);
}

#[test]
fn an_edited_instance_method_reaches_its_users_and_the_default_methods() {
    // `/=` of `Eq Colour` is the default method of the Prelude, which calls
    // `==`, until `over` defines it.
    let src = |tag: &str, eq: &str, over: &str, wrap: &str| {
        format!(
            "
data Colour = Red | Green
instance Show Colour where
  show c = case c of
    Red -> \"{tag}\"
    Green -> \"green\"
instance Eq Colour where
  (==) a b = {eq}
{over}
data Wrap = Wrap Int
instance Show Wrap where
  show w = case w of
    Wrap n -> {wrap}
shown :: Show a => List a -> List String
shown xs = map show xs
differ :: Eq a => a -> List a -> List Bool
differ x xs = map (\\y -> x /= y) xs
cs :: List Colour
cs = [Red, Green]
tip :: IO Unit
tip = putStrLn (show (shown cs) <> show (shown [Wrap 1, Wrap 2]) <> show (differ Red cs) <> show (map (\\c -> c == Green) cs))
"
        )
    };
    let by_text = "show a == show b";
    let a = src("T1", by_text, "", "\"wrap\"");
    let b = src("T2", by_text, "", "\"wrap\"");
    let c = src("T2", "True", "", "\"wrap\"");
    let d = src("T2", "True", "", "show n");
    let e = src("T2", "True", "  (/=) a b = show a == \"T2\"", "show n");
    let f = src(
        "T3",
        by_text,
        "  (/=) a b = show a == \"T2\"",
        "show (n + 1)",
    );
    revisions(&[&a, &b, &c, &d, &e, &f, &e, &d, &a, &c, &a].map(String::clone));
}

#[test]
fn a_parameter_with_the_name_of_a_global_hides_later_edits_of_the_global() {
    let src = |f: &str, k: &str| {
        format!(
            "
k :: Int
k = {k}
f :: Int -> Int
{f}
g :: Int -> Int
g y = f y + k
tip :: IO Unit
tip = putStrLn (show (map f [1, 2, 3]) <> show (map g [1, 2, 3]))
"
        )
    };
    let fs = [
        ("f x = x + k", "10"),
        ("f k = k + k", "10"),
        ("f k = k + k", "11"),
        ("f x = let k = 5 in x + k", "11"),
        ("f x = let k = 5 in x + k", "12"),
        ("f x = x + k", "12"),
        ("f x = (\\k -> x + k) 7 + k", "12"),
        ("f x = (\\k -> x + k) 7 + k", "13"),
        ("f x = case (x, k) of (k, x) -> k + x * 2", "13"),
        ("f x = case (x, k) of (k, x) -> k + x * 2", "14"),
        ("f x = case (x, k) of (a, b) -> a + b * 2", "14"),
        ("f x = x + k", "10"),
    ];
    let sources: Vec<String> = fs.iter().map(|(f, k)| src(f, k)).collect();
    revisions(&sources);
}

#[test]
fn a_changed_annotation_changes_the_instance_its_dependants_use() {
    let src = |ty: &str, lit: &str| {
        format!(
            "
x :: {ty}
x = {lit}
double :: Num a => a -> a
double v = v + v
y :: {ty}
y = double x + 1
tip :: IO Unit
tip = putStrLn (show (x + 1) <> show y <> show (double 2))
"
        )
    };
    let sources = vec![
        src("Int", "3"),
        src("Float", "3"),
        src("Int", "3"),
        src("Float", "4"),
        src("Int", "4"),
    ];
    revisions(&sources);
}

#[test]
fn rows_of_functions_that_read_a_changed_global_are_evaluated_again() {
    let src = |k: &str, items: &str, l1: &str, l2: &str| {
        format!(
            "
k :: Int
k = {k}
items :: List Int
items = [{items}]
apply :: (Int -> Int) -> Int -> Int
apply f x = f x
both :: (Int -> Int) -> List Int -> List Int
both f xs = map (\\x -> apply f x) xs
twice :: (Int -> Int) -> Int -> Int
twice f x = f (f x)
add :: Int -> Int -> Int
add a b = a + b
tip :: IO Unit
tip = putStrLn (show (both ({l1}) items) <> show (both ({l2}) items) <> show (map (apply ({l1})) items) <> show (map (twice (add k)) items) <> show (map (twice ({l2})) items))
"
        )
    };
    let sources = vec![
        src("1", "1, 2, 3", "\\n -> n + k", "\\n -> n * 2"),
        src("2", "1, 2, 3", "\\n -> n + k", "\\n -> n * 2"),
        src("2", "1, 2, 3", "\\n -> n * 2", "\\n -> n + k"),
        src("3", "1, 2, 3", "\\n -> n * 2", "\\n -> n + k"),
        src("3", "1, 5, 3", "\\n -> n * 2", "\\n -> n + k"),
        src("3", "1, 5, 3", "add 2", "add k"),
        src("4", "1, 5, 3", "add 2", "add k"),
        src("4", "5, 1, 3, 3", "add 2", "add 2"),
        src("1", "1, 2, 3", "\\n -> n + k", "\\n -> n * 2"),
    ];
    revisions(&sources);
}

#[test]
fn equal_elements_stay_apart_when_one_is_edited_and_reverted() {
    let src = |items: &str, n: &str| {
        format!(
            "
h :: Int -> Int
h n = n * 3 + 1
items :: List Int
items = [{items}]
chk :: Int -> Int
chk n = if n < 0 then error \"neg\" else h n
tip :: IO Unit
tip = putStrLn (show (take {n} (map chk items)) <> show (take {n} items))
"
        )
    };
    let seqs = [
        ("h 5, h 5, h 5", "3"),
        ("h 5, h 6, h 5", "3"),
        ("h 5, h 5, h 5", "3"),
        ("h 5, h 5", "3"),
        ("h 5, h 5, h 5, h 5", "4"),
        ("h 5, 0 - 1, h 5, h 5", "1"),
        ("h 5, 0 - 1, h 5, h 5", "2"),
        ("h 5, h 5, 0 - 1, h 5", "2"),
        ("h 5, h 5, 0 - 1, h 5", "3"),
        ("h 5, h 5, h 5", "3"),
        ("h 6, h 5, h 5", "3"),
        ("h 5, h 5, h 6", "3"),
        ("h 5, h 6, h 5", "3"),
        ("error \"a\", error \"a\", h 5", "0"),
        ("error \"a\", error \"b\", h 5", "1"),
        ("h 5, error \"b\", h 5", "1"),
        ("h 5, h 5, h 5", "3"),
    ];
    let sources: Vec<String> = seqs.iter().map(|(i, n)| src(i, n)).collect();
    revisions(&sources);
}

#[test]
fn the_same_program_reads_other_input_on_its_next_run() {
    let src = |items: &str, sep: &str| {
        format!(
            "
items :: List Int
items = [{items}]
dec :: String -> Int -> String
dec l n = l <> \"{sep}\" <> show n
tip :: IO Unit
tip = getLine >>= \\l -> putStrLn (unwords (map (dec l) items)) >>= \\_ -> getLine >>= \\m -> putStrLn (unwords (map (\\n -> m <> l <> show n) items))
"
        )
    };
    let a = src("1, 2, 3", ":");
    let b = src("1, 2, 4", ":");
    let c = src("1, 2, 4", "-");
    sequence(&[
        (&a, &["a", "b"]),
        (&a, &["c", "d"]),
        (&a, &["a", "b"]),
        (&b, &["a", "b"]),
        (&b, &["x", "b"]),
        (&c, &["x", "y"]),
        (&c, &["x"]),
        (&c, &[]),
        (&a, &["q", "r"]),
    ]);
}

#[test]
fn mutually_recursive_globals_and_cyclic_lists_follow_an_edit_of_one() {
    let src = |base: &str, off: &str, odd: &str, mk: &str| {
        format!(
            "
isEven :: Int -> Bool
isEven n = if n == 0 then True else isOdd (n - 1)
isOdd :: Int -> Bool
isOdd n = {odd}
base :: Bool
base = {base}
off :: Int
off = {off}
mk :: Int -> Int -> Int
mk a = {mk}
fs :: List (Int -> Int)
fs = map mk [1, 2, 3]
ones :: List Int
ones = 1 : twos
twos :: List Int
twos = off : ones
tip :: IO Unit
tip = putStrLn (show (map isEven [1, 2, 3, 4]) <> show (map (\\f -> f 10) fs) <> show (take 5 ones))
"
        )
    };
    let o1 = "if n == 0 then base else isEven (n - 1)";
    let o2 = "if n == 0 then not base else isEven (n - 1)";
    let m1 = "let g = \\b -> a + b + off in g";
    let m2 = "let g = \\b -> a + b * off in g";
    let m3 = "let go = \\c -> c + a + off in \\b -> go b";
    let sources = vec![
        src("False", "1", o1, m1),
        src("True", "1", o1, m1),
        src("True", "2", o1, m1),
        src("True", "2", o2, m1),
        src("True", "2", o2, m2),
        src("False", "3", o2, m2),
        src("False", "3", o2, m3),
        src("False", "4", o2, m3),
        src("False", "1", o1, m1),
    ];
    revisions(&sources);
}

#[test]
fn reordered_constructors_change_the_derived_order() {
    let src = |ty: &str, alias: &str, mk: &str, op: &str, label: &str| {
        format!(
            "
data T = {ty} deriving (Eq, Ord, Show)
data R = R {{ {alias} }}
mk :: Int -> R
mk n = {mk}
infixl 6 (+++)
(+++) :: Int -> Int -> Int
(+++) a b = {op}
ts :: List T
ts = [A, B 1, C]
describe :: T -> String
describe t =
    let
        go u =
            case u of
                B n -> \"b\" <> show (n +++ 1)
                _ -> show u
    in
    go t <> \"{label}\"
tip :: IO Unit
tip = putStrLn (show (map (\\t -> compare t (B 1)) ts) <> show (map describe ts) <> show (map (\\n -> (mk n).x) [1, 2]) <> show (maximum [A, C]))
"
        )
    };
    let v = vec![
        src("A | B Int | C", "x :: Int", "R { x = n }", "a + b", "!"),
        src("C | B Int | A", "x :: Int", "R { x = n }", "a + b", "!"),
        src(
            "C | B Int | A",
            "x :: Int, y :: Int",
            "R { x = n, y = 2 }",
            "a + b",
            "!",
        ),
        src(
            "C | B Int | A",
            "x :: Int, y :: Int",
            "R { x = n, y = 2 }",
            "a * b + 1",
            "!",
        ),
        src(
            "C | B Int | A",
            "x :: Int, y :: Int",
            "R { x = n, y = 2 }",
            "a * b + 1",
            "\\\"q\\\"\\n",
        ),
        src("A | B Int | C", "x :: Int", "R { x = n +++ n }", "a + b", "!"),
        src("A | C | B Int", "x :: Int", "R { x = n +++ n }", "a + b", ""),
    ];
    revisions(&v);
}

/// Write the first `budget` nodes of the value at `root`, depth first, and
/// force only those. An error is written as its kind.
fn read(
    reader: &mut ValueReader<'_>,
    root: Result<ValueHandle, Outcome>,
    mut budget: usize,
) -> String {
    let mut out = String::new();
    let mut todo = vec![root];
    while let Some(value) = todo.pop() {
        let value = match value {
            Ok(value) => value,
            Err(Outcome::Runtime(error)) => {
                out.push_str(&format!("<{:?}> ", error.kind));
                continue;
            }
            Err(error) => {
                out.push_str(&format!("<{error:?}> "));
                continue;
            }
        };
        if budget == 0 {
            out.push_str("... ");
            continue;
        }
        budget -= 1;
        let fields = match reader.view(value).unwrap() {
            ValueView::Literal(literal) => {
                out.push_str(&format!("{literal:?} "));
                0
            }
            ValueView::Constructor(name, fields) => {
                out.push_str(&format!("{}/{fields} ", name.name));
                fields
            }
            ValueView::Tuple(fields) => {
                out.push_str(&format!("tuple/{fields} "));
                fields
            }
            _ => {
                out.push_str("other ");
                0
            }
        };
        let children = reader.children(value, 0, fields).unwrap();
        for child in children.into_iter().rev() {
            todo.push(reader.force(child.handle));
        }
    }
    out
}

#[test]
fn a_value_read_in_part_at_every_revision_matches_a_new_session() {
    let source = |k: i64, items: &str, f: &str| {
        format!(
            "
k :: Int
k = {k}
items :: List Int
items = [{items}]
f :: Int -> Int
f n = {f}
pairs :: List (Int, Int)
pairs = map (\\n -> (n, f n)) items
val :: List (Int, List (Int, Int))
val = [(k, pairs), (f k, map (\\p -> (snd p, fst p)) pairs), (length items, [])]
"
        )
    };
    let revisions = [
        (1, "1, 2, 3", "n + k"),
        (2, "1, 2, 3", "n + k"),
        (2, "1, 5, 3", "n + k"),
        (2, "1, 5, 3", "if n > 4 then error \"big\" else n * k"),
        (3, "1, 5, 3", "if n > 4 then error \"big\" else n * k"),
        (3, "1, 3", "if n > 4 then error \"big\" else n * k"),
        (3, "1, 3, 3, 4", "quot n (k - 3)"),
        (4, "1, 3, 3, 4", "quot n (k - 3)"),
        (1, "1, 2, 3", "n + k"),
    ];
    // Each budget stops at another depth, so each revision finds other parts
    // of the kept value evaluated.
    for budgets in [
        [2, 40, 7, 13, 1, 40, 5, 9, 40],
        [40, 3, 40, 1, 40, 2, 40, 4, 6],
    ] {
        let mut rerun = Rerun::new(Limits::default());
        for ((k, items, f), budget) in revisions.iter().zip(budgets) {
            let program = build(&source(*k, items, f));
            let root = rerun.evaluate(&program, &name("val"));
            let got = read(&mut rerun.read_values().unwrap(), root, budget);
            let mut session = Session::new(program.clone(), Limits::default());
            let root = session.evaluate(&name("val"));
            let expected = read(&mut session.read_values(), root, budget);
            assert_eq!(
                got,
                expected,
                "{:?}\n{}",
                rerun.report(),
                source(*k, items, f)
            );
        }
    }
}

#[test]
fn a_program_that_outgrows_the_size_limit_starts_again_with_the_same_results() {
    // Every element changes at every revision, so each step appends a whole
    // list to the program that the kept session holds.
    let source = |count: usize, shift: usize| {
        let items: Vec<String> = (0..count)
            .map(|i| format!("p + {}", (i * 7 + shift) % 1000))
            .collect();
        format!(
            "
f :: Int -> List Int
f p = [{}]
tip :: IO Unit
tip = putStrLn (show (foldr (\\a b -> a + b) 0 (f {shift})))
",
            items.join(", ")
        )
    };
    let mut rerun = Rerun::new(Limits::default());
    let (mut kept, mut restarted) = (0, 0);
    for i in 0..30 {
        step(&mut rerun, &source(400 + (i % 7) * 13, i * 31), &[]);
        let report = rerun.report();
        kept += report.kept_values as usize;
        restarted += (report.new_session == Some(NewSession::NoStep)) as usize;
    }
    if KEEPS {
        assert!(
            restarted > 0 && kept > restarted * 2,
            "{kept} kept, {restarted} restarted"
        );
    }
}

#[test]
fn a_collection_drops_the_rows_whose_key_cells_died_and_keeps_the_others() {
    let source = |items: &[usize], bonus: usize| {
        let items: Vec<String> = items.iter().map(|i| format!("total {i} 0")).collect();
        format!(
            "
total :: Int -> Int -> Int
total n acc = if n == 0 then acc else total (n - 1) (acc + n)
bonus :: Int
bonus = {bonus}
items :: List Int
items = [{}]
tip :: IO Unit
tip = putStrLn (show (map (\\x -> x * 2) items)) >>= \\_ -> putStrLn (show bonus)
",
            items.join(", ")
        )
    };
    let mut items: Vec<usize> = (100..140).collect();
    let fresh = {
        let mut session = Session::new(build(&source(&items, 0)), Limits::default());
        session
            .run(&name("tip"), &mut CapturedIo::default())
            .unwrap();
        session.heap_entries()
    };
    let limits = Limits {
        heap_entries: fresh * 3,
        ..Limits::default()
    };
    let mut rerun = Rerun::new(limits);
    step(&mut rerun, &source(&items, 0), &[]);
    let (mut freed, mut hits_after_collection) = (0, 0);
    for round in 0..40 {
        // Replace one element: the row of the old element has a key cell
        // that nothing reaches any more. The other rows stay in use.
        items[round % 40] = 200 + round;
        step(&mut rerun, &source(&items, round), &[]);
        let report = rerun.report();
        if freed > 0 {
            hits_after_collection += report.row_hits;
        }
        freed += report.freed;
    }
    if COLLECTS {
        assert!(freed > 0);
        assert!(hits_after_collection > 0);
    }
}
