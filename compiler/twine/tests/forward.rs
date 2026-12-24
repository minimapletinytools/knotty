//! A `Provenance::ResultOnly` session against a default session: the same
//! values, laziness, errors and limits, with fewer thunk evaluations.
use knot_checker::check::{check_library_program, check_program};
use knot_core::{GlobalName, Literal, Program};
use std::sync::Arc;
use twine::{
    CapturedIo, Inspection, InspectionBudget, Limits, Outcome, Provenance, RuntimeErrorKind,
    Session, TrackingLimits, ValueView,
};

fn build(source: &str) -> Arc<Program> {
    let source = format!("module Test exposing (..)\n{source}");
    let ast =
        knot_syntax::parse(&source).unwrap_or_else(|e| panic!("{}\n{source}", e.render(&source)));
    let canonical = knot_canonical::canonicalize_module(&ast, None).unwrap();
    let user = check_program(&canonical).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    Arc::new(knot_core::lower(&[
        check_library_program("Prelude").unwrap(),
        user,
    ]))
}
fn name(n: &str) -> GlobalName {
    GlobalName {
        module: vec!["Test".into()],
        name: n.into(),
    }
}
/// Return a default session and a result-only session of the same program.
fn both(source: &str) -> [Session; 2] {
    let program = build(source);
    [
        Session::new(program.clone(), Limits::default()),
        Session::forward(program, Limits::default()),
    ]
}
fn int(s: &mut Session, n: &str) -> i64 {
    let v = s.evaluate(&name(n)).unwrap();
    let ValueView::Literal(Literal::Int(n)) = s.view(v).unwrap() else {
        panic!("{:?}", s.view(v));
    };
    *n
}

const CLOSED_IN_A_FUNCTION: &str = "\
scale :: Int -> Int
scale x = x * (3 + 4) + length [10, 20, 30]
total :: Int
total = sum (map scale [1, 2, 3, 4, 5, 6, 7, 8])
tip = print total
";

#[test]
fn a_closed_expression_in_a_function_is_evaluated_once() {
    let [mut per_use, mut forward] = both(CLOSED_IN_A_FUNCTION);
    assert_eq!(per_use.provenance(), Provenance::PerUse);
    assert_eq!(forward.provenance(), Provenance::ResultOnly);
    assert_eq!(int(&mut per_use, "total"), 276);
    assert_eq!(int(&mut forward, "total"), 276);
    let (a, b) = (per_use.stats(), forward.stats());
    assert!(
        b.thunk_evaluations < a.thunk_evaluations,
        "{} thunk evaluations result-only, {} per use",
        b.thunk_evaluations,
        a.thunk_evaluations
    );
    assert!(b.steps < a.steps);
    assert!(forward.heap_entries() < per_use.heap_entries());
}

#[test]
fn both_modes_print_the_same_lines() {
    for mut session in both(CLOSED_IN_A_FUNCTION) {
        let mut io = CapturedIo::default();
        session.run(&name("tip"), &mut io).unwrap();
        assert_eq!(io.output, ["276"]);
    }
}

#[test]
fn an_unused_failing_closed_argument_is_never_forced() {
    for mut session in both(
        "first :: Int -> Int -> Int\nfirst a b = a\nkeep :: Int -> Int\nkeep x = first x (error \"unused\")\ntotal :: Int\ntotal = keep 1 + keep 2 + keep 3\n",
    ) {
        assert_eq!(int(&mut session, "total"), 6);
    }
}

#[test]
fn a_failing_closed_expression_raises_the_same_error() {
    let source = "\
broken :: Int -> Int
broken x = x + quot 1 0
first :: Int
first = broken 1
second :: Int
second = broken 2
fine :: Int
fine = 42
";
    let [mut per_use, mut forward] = both(source);
    let expected = per_use.evaluate(&name("first")).unwrap_err();
    assert!(matches!(&expected, Outcome::Runtime(e) if e.kind == RuntimeErrorKind::DivideByZero));
    // The first failure is the same error, trace included.
    assert_eq!(forward.evaluate(&name("first")).unwrap_err(), expected);
    // A second activation shares the failed cell. Its error is the same too:
    // the trace names the cell and then the thunks of the second activation,
    // and none of the thunks that demanded the cell the first time.
    assert_eq!(
        forward.evaluate(&name("second")).unwrap_err(),
        per_use.evaluate(&name("second")).unwrap_err()
    );
    assert_eq!(int(&mut forward, "fine"), 42);
}

#[test]
fn step_and_heap_limits_still_abandon_the_session() {
    let program = build(CLOSED_IN_A_FUNCTION);
    let mut used = Session::forward(program.clone(), Limits::default());
    int(&mut used, "total");
    for limits in [
        Limits {
            steps: used.stats().steps / 2,
            ..Limits::default()
        },
        Limits {
            heap_entries: used.heap_entries() / 2,
            ..Limits::default()
        },
    ] {
        let mut session = Session::forward(program.clone(), limits);
        assert_eq!(
            session.evaluate(&name("total")).unwrap_err(),
            Outcome::BudgetExhausted
        );
        assert_eq!(
            session.evaluate(&name("total")).unwrap_err(),
            Outcome::Abandoned
        );
    }
}

#[test]
fn an_interrupted_inspection_leaves_no_shared_cell_behind() {
    let program = build(CLOSED_IN_A_FUNCTION);
    let mut reference = Session::forward(program.clone(), Limits::default());
    int(&mut reference, "total");
    // Interrupt the evaluation after every possible number of steps. Each
    // interruption discards the thunks the inspection allocated; the full
    // evaluation that follows must not read one of them.
    for steps in (1..reference.stats().steps).step_by(7) {
        let mut session = Session::forward(program.clone(), Limits::default());
        let handle = session.global_handle(&name("total")).unwrap();
        let budget = InspectionBudget {
            steps,
            ..InspectionBudget::default()
        };
        match session.inspect(handle, budget).unwrap() {
            Inspection::Truncated | Inspection::Evaluated(_) => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(int(&mut session, "total"), 276, "after {steps} steps");
    }
}

#[test]
fn a_result_only_session_refuses_tracking_and_gives_no_graph_to_a_default_session() {
    let program = build(CLOSED_IN_A_FUNCTION);
    let mut forward = Session::forward(program.clone(), Limits::default());
    assert!(forward
        .enable_dependency_tracking(TrackingLimits::default())
        .is_err());
    int(&mut forward, "total");
    let mut per_use = Session::new(program.clone(), Limits::default());
    assert_eq!(per_use.reuse_from(&forward).heap_entries, 0);
    assert_eq!(int(&mut per_use, "total"), 276);
    // The other direction keeps working: a result-only session can take the
    // graph of a default session.
    let mut next = Session::forward(program, Limits::default());
    next.reuse_from(&per_use);
    assert_eq!(int(&mut next, "total"), 276);
}

#[test]
fn a_closed_expression_that_demands_itself_reports_a_loop() {
    let program = build("spin :: Int -> Int\nspin x = x + spin 1\nstuck :: Int\nstuck = spin 0\n");
    let limits = Limits {
        steps: 200_000,
        ..Limits::default()
    };
    // A default session gives every `spin 1` its own thunk and recurses until
    // the budget runs out.
    let mut per_use = Session::new(program.clone(), limits.clone());
    assert_eq!(
        per_use.evaluate(&name("stuck")).unwrap_err(),
        Outcome::BudgetExhausted
    );
    // A result-only session shares one cell for `spin 1`, and evaluating that
    // cell demands it again.
    let mut forward = Session::forward(program, limits);
    let error = forward.evaluate(&name("stuck")).unwrap_err();
    assert!(
        matches!(&error, Outcome::Runtime(e) if e.kind == RuntimeErrorKind::Loop),
        "{error:?}"
    );
}

/// Run `tip` in a default session and in a result-only session of `source`,
/// with `input` as the lines of standard input. Return the printed lines and
/// the error of the run, after asserting that both sessions agree on them.
fn run_both(source: &str, input: &[&str]) -> (Vec<String>, Option<Outcome>) {
    let [per_use, forward] = both(source).map(|mut session| {
        let mut io = CapturedIo {
            input: input.iter().map(|line| line.to_string()).collect(),
            ..Default::default()
        };
        let error = session.run(&name("tip"), &mut io).err();
        (io.output, error)
    });
    assert_eq!(per_use, forward, "{source}");
    per_use
}

/// Evaluate the `Int` global `n` and return its value or the error.
fn int_or_error(s: &mut Session, n: &str) -> Result<i64, Outcome> {
    let v = s.evaluate(&name(n))?;
    match s.view(v).unwrap() {
        ValueView::Literal(Literal::Int(n)) => Ok(*n),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_loop_through_a_closed_expression_is_reported_at_that_expression() {
    let source = "g :: Int\ng = f 0\nf :: Int -> Int\nf x = x + (g + 1)\ntip = print (f 5)\n";
    let span = |text: &str| {
        let start = "module Test exposing (..)\n".len() + source.find(text).unwrap();
        (start as u32, (start + text.len()) as u32)
    };
    let [per_use, forward] = both(source).map(|mut session| {
        match session.run(&name("tip"), &mut CapturedIo::default()) {
            Err(Outcome::Runtime(e)) if e.kind == RuntimeErrorKind::Loop => {
                (e.origin.span.start, e.origin.span.end)
            }
            other => panic!("{other:?}"),
        }
    });
    // A default session gives the `g + 1` of each call of `f` its own thunk,
    // so the first thunk it demands twice is the global `g`.
    assert_eq!(per_use, span("f 0"));
    // A result-only session shares one cell for `g + 1`, and demands that
    // cell again before it demands `g` again.
    assert_eq!(forward, span("g + 1"));
}

#[test]
fn a_branch_that_fails_for_one_argument_fails_only_for_that_argument() {
    let source = "\
pick :: Int -> Int
pick x = if x > 0 then x else error \"neg\"
one :: Int
one = pick 1
two :: Int
two = pick 2
zero :: Int
zero = pick 0
";
    let [mut per_use, mut forward] = both(source);
    for (global, expected) in [("one", Some(1)), ("two", Some(2)), ("zero", None)] {
        let (a, b) = (
            int_or_error(&mut per_use, global),
            int_or_error(&mut forward, global),
        );
        assert_eq!(a, b, "{global}");
        assert_eq!(a.ok(), expected, "{global}");
    }
}

#[test]
fn a_recursive_reader_echoes_every_line_of_input() {
    let (output, error) = run_both(
        "echo :: IO ()\necho = do\n  line <- getLine\n  putStrLn (line <> \"!\")\n  echo\ntip = echo\n",
        &["a", "b", "c"],
    );
    assert_eq!(output, ["a!", "b!", "c!"]);
    assert!(
        matches!(&error, Some(Outcome::Runtime(e)) if e.kind == RuntimeErrorKind::EndOfInput),
        "{error:?}"
    );
}

#[test]
fn an_overloaded_function_with_a_closed_part_agrees_at_three_types() {
    let (output, error) = run_both(
        "\
label :: Show a => a -> String
label x = show x <> (\"<\" <> show (length [10, 20, 30]) <> \">\")
twice :: Num a => a -> a
twice x = x + x * fromInteger (toInteger (length [1, 2]))
i :: Int
i = 5
x :: Float
x = 1.5
n :: Integer
n = 7
tip = do
  putStrLn (label (twice i))
  putStrLn (label (twice x))
  putStrLn (label (twice n))
  putStrLn (label True)
  putStrLn (label (twice (i + 1)))
",
        &[],
    );
    assert_eq!(error, None);
    assert_eq!(output, ["15<3>", "4.5<3>", "21<3>", "True<3>", "18<3>"]);
}

#[test]
fn the_same_error_wins_when_two_operands_fail() {
    let source = "\
f :: Int -> Int
f x = (if x > 1 then error \"a\" else 0) + quot 1 0
high :: Int
high = f 2
low :: Int
low = f 0
again :: Int
again = f 3
";
    let [mut per_use, mut forward] = both(source);
    for global in ["high", "low", "again", "high"] {
        let (a, b) = (
            int_or_error(&mut per_use, global),
            int_or_error(&mut forward, global),
        );
        assert!(a.is_err(), "{global}");
        assert_eq!(a, b, "{global}");
    }
}

#[test]
fn a_closed_expression_too_large_to_classify_evaluates_to_the_same_value() {
    // 80 additions are more nodes than a result-only session visits to
    // classify one expression, so the session treats the sum as open.
    let terms: Vec<String> = (1..=80).map(|n| n.to_string()).collect();
    let source = format!(
        "wide :: Int -> Int\nwide x = x + ({})\ntotal :: Int\ntotal = wide 1 + wide 2 + wide 3\n",
        terms.join(" + ")
    );
    let [mut per_use, mut forward] = both(&source);
    assert_eq!(int(&mut per_use, "total"), 3 * 3240 + 6);
    assert_eq!(int(&mut forward, "total"), 3 * 3240 + 6);
}

const CLOSED_AND_ANOTHER_CALL: &str = "\
scale :: Int -> Int
scale x = x * (3 + 4) + length [10, 20, 30]
total :: Int
total = sum (map scale [1, 2, 3, 4, 5, 6, 7, 8])
other :: Int
other = scale 100
";

#[test]
fn a_result_only_session_reuses_another_after_it_shared_cells() {
    let program = build(CLOSED_AND_ANOTHER_CALL);
    let mut first = Session::forward(program.clone(), Limits::default());
    assert_eq!(int(&mut first, "total"), 276);
    let mut second = Session::forward(program, Limits::default());
    second.reuse_from(&first);
    assert_eq!(int(&mut second, "other"), 703);
    assert_eq!(int(&mut second, "total"), 276);
    assert_eq!(int(&mut first, "other"), 703);
}

#[cfg(feature = "incremental")]
#[test]
fn a_fork_of_a_result_only_session_starts_with_its_shared_cells() {
    let program = build(CLOSED_AND_ANOTHER_CALL);
    let mut first = Session::forward(program, Limits::default());
    assert_eq!(int(&mut first, "total"), 276);
    let mut fork = first
        .try_fork(Limits::default())
        .unwrap()
        .fork
        .expect("a session without IO values forks")
        .session;
    assert_eq!(fork.provenance(), Provenance::ResultOnly);
    assert_eq!(int(&mut fork, "other"), 703);
    assert_eq!(int(&mut fork, "total"), 276);
    // The cells that the fork allocated are not cells of `first`.
    assert_eq!(int(&mut first, "other"), 703);
}
