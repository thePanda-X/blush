//! Damerau edit distance where slips that are easy to make on a QWERTY keyboard cost less.

pub const MAX_LEN: usize = 28;
/// The least any single edit involving a letter found in only one of the words can cost.
pub const CHEAPEST_LETTER_MISMATCH: f32 = NEIGHBOUR;

const SUBSTITUTION: f32 = 1.15;
const NEIGHBOUR: f32 = 0.8;
const FIRST_LETTER: f32 = 0.4;
const EXTRA: f32 = 1.0;
const EXTRA_NEIGHBOUR: f32 = 0.8;
const MISSING: f32 = 0.9;
const REPEAT: f32 = 0.6;
const TRANSPOSITION: f32 = 0.6;
const APOSTROPHE: f32 = 0.25;

const NEIGHBOURS: [u32; 26] = neighbours();

const fn neighbours() -> [u32; 26] {
    let rows: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
    let mut table = [0u32; 26];
    let mut row = 0;
    while row < 3 {
        let mut column = 0;
        while column < rows[row].len() {
            let key = (rows[row][column] - b'a') as usize;
            // Left on the same row, then the two keys above.
            let others = [
                if column > 0 { Some(rows[row][column - 1]) } else { None },
                if row > 0 { Some(rows[row - 1][column]) } else { None },
                if row > 0 && column + 1 < rows[row - 1].len() { Some(rows[row - 1][column + 1]) } else { None },
            ];
            let mut i = 0;
            while i < 3 {
                if let Some(other) = others[i] {
                    let other = (other - b'a') as usize;
                    table[key] |= 1 << other;
                    table[other] |= 1 << key;
                }
                i += 1;
            }
            column += 1;
        }
        row += 1;
    }
    table
}

fn are_neighbours(a: u8, b: u8) -> bool {
    a.is_ascii_lowercase() && b.is_ascii_lowercase() && NEIGHBOURS[(a - b'a') as usize] & (1 << (b - b'a')) != 0
}

fn extra(typed: &[u8], i: usize) -> f32 {
    match typed[i - 1] {
        b'\'' => APOSTROPHE,
        _ if i == 1 => EXTRA,
        c if c == typed[i - 2] => REPEAT,
        c if are_neighbours(c, typed[i - 2]) => EXTRA_NEIGHBOUR,
        _ => EXTRA,
    }
}

fn missing(target: &[u8], j: usize) -> f32 {
    match target[j - 1] {
        b'\'' => APOSTROPHE,
        c if j > 1 && c == target[j - 2] => REPEAT,
        _ => MISSING,
    }
}

/// Distance between two folded words, or `None` if it is above `max`. Both must be at most `MAX_LEN` long.
pub fn between(typed: &[u8], target: &[u8], max: f32) -> Option<f32> {
    let mut rows = [[0f32; MAX_LEN + 1]; 3];
    let [before_previous, previous, current] = &mut rows;
    let (mut before_previous, mut previous, mut current) = (before_previous, previous, current);
    let width = target.len();
    for j in 1..=width {
        previous[j] = previous[j - 1] + missing(target, j);
    }

    let mut previous_minimum = 0.0;
    for i in 1..=typed.len() {
        let letter = typed[i - 1];
        let extra = extra(typed, i);
        current[0] = previous[0] + extra;
        let mut minimum = current[0];
        for j in 1..=width {
            let wanted = target[j - 1];
            let mut cost = previous[j - 1];
            if letter != wanted {
                cost += if are_neighbours(letter, wanted) { NEIGHBOUR } else { SUBSTITUTION };
                if i == 1 && j == 1 {
                    cost += FIRST_LETTER;
                }
            }
            cost = cost.min(previous[j] + extra).min(current[j - 1] + missing(target, j));
            if i > 1 && j > 1 && letter != wanted && letter == target[j - 2] && typed[i - 2] == wanted {
                cost = cost.min(before_previous[j - 2] + TRANSPOSITION);
            }
            current[j] = cost;
            minimum = minimum.min(cost);
        }
        // A transposition can still reach back one row, so both rows must be over the limit.
        if minimum > max && previous_minimum + TRANSPOSITION > max {
            return None;
        }
        previous_minimum = minimum;
        (before_previous, previous, current) = (previous, current, before_previous);
    }
    (previous[width] <= max).then_some(previous[width])
}
