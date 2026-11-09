//! Guardrail #7: undo round-trip.
//!
//! Models the command layer from `features/project-model.md`: applying a
//! command returns its inverse. Undo applies the inverse (which returns the
//! redo command), and redo applies that.

use std::fmt::Debug;

use crate::rng::SeededRng;

/// The spec caps the property test at 200 cases.
pub const MAX_CASES: u32 = 200;

/// Runs `cases` random cases (at most [`MAX_CASES`]). Each case starts from
/// `initial`, applies up to `max_steps` commands from `gen`, then checks:
/// - undoing all of them gives back `initial`, and
/// - redoing all of them gives back the state before undo.
///
/// `gen` sees the current state, so it can pick valid targets (existing layer
/// IDs, for example). Case `i` uses seed `i`, so failures reproduce exactly.
pub fn check_undo_roundtrip<S, C, G, A>(
    initial: &S,
    cases: u32,
    max_steps: usize,
    mut generate: G,
    mut apply: A,
) -> Result<(), String>
where
    S: Clone + PartialEq + Debug,
    C: Clone + Debug,
    G: FnMut(&S, &mut SeededRng) -> C,
    A: FnMut(&mut S, C) -> C,
{
    if cases > MAX_CASES {
        return Err(format!("{cases} cases exceeds the cap of {MAX_CASES}"));
    }
    for case in 0..cases {
        let mut rng = SeededRng::new(u64::from(case));
        let steps = (rng.next_u64() % (max_steps as u64 + 1)) as usize;
        let mut state = initial.clone();
        let mut applied = Vec::with_capacity(steps);
        let mut undo_stack = Vec::with_capacity(steps);
        for _ in 0..steps {
            let cmd = generate(&state, &mut rng);
            applied.push(cmd.clone());
            undo_stack.push(apply(&mut state, cmd));
        }
        let edited = state.clone();

        let mut redo_stack = Vec::with_capacity(steps);
        while let Some(inverse) = undo_stack.pop() {
            redo_stack.push(apply(&mut state, inverse));
        }
        if state != *initial {
            return Err(report(case, "undo all", &applied, initial, &state));
        }

        while let Some(redo) = redo_stack.pop() {
            apply(&mut state, redo);
        }
        if state != edited {
            return Err(report(case, "redo all", &applied, &edited, &state));
        }
    }
    Ok(())
}

fn report<S: Debug, C: Debug>(case: u32, what: &str, cmds: &[C], want: &S, got: &S) -> String {
    format!(
        "undo round-trip case {case} (seed {case}): after {what}, state differs\n\
         commands: {cmds:#?}\nexpected: {want:#?}\ngot: {got:#?}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A toy model with the same command shapes as the project: set, insert,
    /// remove and move.
    #[derive(Clone, Debug)]
    enum Cmd {
        Set(usize, i32),
        Insert(usize, i32),
        Remove(usize),
        Move(usize, usize),
    }

    #[allow(clippy::ptr_arg)] // must match the harness's `&S`
    fn generate(s: &Vec<i32>, rng: &mut SeededRng) -> Cmd {
        let pick = |rng: &mut SeededRng, n: usize| (rng.next_u64() % n as u64) as usize;
        let v = (rng.next_u64() % 100) as i32;
        if s.is_empty() {
            return Cmd::Insert(0, v);
        }
        match rng.next_u64() % 4 {
            0 => Cmd::Set(pick(rng, s.len()), v),
            1 => Cmd::Insert(pick(rng, s.len() + 1), v),
            2 => Cmd::Remove(pick(rng, s.len())),
            _ => Cmd::Move(pick(rng, s.len()), pick(rng, s.len())),
        }
    }

    fn apply(s: &mut Vec<i32>, cmd: Cmd) -> Cmd {
        match cmd {
            Cmd::Set(i, v) => Cmd::Set(i, std::mem::replace(&mut s[i], v)),
            Cmd::Insert(i, v) => {
                s.insert(i, v);
                Cmd::Remove(i)
            }
            Cmd::Remove(i) => Cmd::Insert(i, s.remove(i)),
            Cmd::Move(from, to) => {
                let v = s.remove(from);
                s.insert(to, v);
                Cmd::Move(to, from)
            }
        }
    }

    #[test]
    fn correct_inverses_pass() {
        check_undo_roundtrip(&vec![1, 2, 3], MAX_CASES, 30, generate, apply).unwrap();
    }

    #[test]
    fn wrong_inverse_is_caught() {
        // Bug: the inverse of Set restores a constant, not the old value.
        let buggy = |s: &mut Vec<i32>, cmd: Cmd| match cmd {
            Cmd::Set(i, v) => {
                s[i] = v;
                Cmd::Set(i, 0)
            }
            other => apply(s, other),
        };
        let err = check_undo_roundtrip(&vec![1, 2, 3], 50, 30, generate, buggy).unwrap_err();
        assert!(err.contains("state differs"), "{err}");
    }

    #[test]
    fn non_reversible_redo_is_caught() {
        // Bug: Remove's inverse inserts a constant, not the removed value. Undo
        // of an Insert still looks right; only redo exposes it.
        let buggy = |s: &mut Vec<i32>, cmd: Cmd| match cmd {
            Cmd::Remove(i) => {
                s.remove(i);
                Cmd::Insert(i, 99)
            }
            other => apply(s, other),
        };
        let flat = |_: &Vec<i32>, rng: &mut SeededRng| Cmd::Insert(0, (rng.next_u64() % 9) as i32);
        let err = check_undo_roundtrip(&vec![], 10, 1, flat, buggy).unwrap_err();
        assert!(err.contains("after redo all"), "{err}");
    }

    #[test]
    fn case_cap_is_enforced() {
        assert!(check_undo_roundtrip(&vec![0], MAX_CASES + 1, 1, generate, apply).is_err());
    }
}
