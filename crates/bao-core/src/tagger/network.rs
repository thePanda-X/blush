//! Runs the network: a small transformer encoder with one answer per word.

use std::sync::LazyLock;

use super::{CASES, CLOSING, Input, OPENING, Subwords};

/// Whole numbers with a scale per row, a quarter of the size.
struct Packed {
    columns: usize,
    scales: Vec<f32>,
    values: &'static [i8],
}

impl Packed {
    fn row(&self, row: usize) -> impl Iterator<Item = f32> {
        let scale = self.scales[row];
        self.values[row * self.columns..][..self.columns].iter().map(move |&v| f32::from(v) * scale)
    }

    fn dot(&self, row: usize, other: &[f32]) -> f32 {
        const LANES: usize = 16;
        let mut sums = [0.0; LANES];
        let values = &self.values[row * self.columns..][..self.columns];
        for (values, other) in values.as_chunks::<LANES>().0.iter().zip(other.as_chunks::<LANES>().0) {
            for i in 0..LANES {
                sums[i] += f32::from(values[i]) * other[i];
            }
        }
        sums.iter().sum::<f32>() * self.scales[row]
    }
}

struct Linear {
    inputs: usize,
    outputs: usize,
    /// A row per output.
    weights: Vec<f32>,
    bias: Vec<f32>,
}

impl Linear {
    fn run(&self, input: &[f32]) -> Vec<f32> {
        let rows = input.len() / self.inputs;
        let mut output = Vec::with_capacity(rows * self.outputs);
        for _ in 0..rows {
            output.extend_from_slice(&self.bias);
        }
        multiply(
            (rows, self.inputs, self.outputs),
            (input, self.inputs, 1),
            (&self.weights, 1, self.inputs),
            1.0,
            &mut output,
            self.outputs,
        );
        output
    }
}

/// `output += scale * a * b`. Each matrix comes with its distance between rows and between columns.
fn multiply(
    (rows, inner, columns): (usize, usize, usize),
    (a, a_row, a_column): (&[f32], usize, usize),
    (b, b_row, b_column): (&[f32], usize, usize),
    scale: f32,
    output: &mut [f32],
    output_row: usize,
) {
    if rows == 0 || inner == 0 || columns == 0 {
        return;
    }
    let last = |rows: usize, columns: usize, row: usize, column: usize| (rows - 1) * row + (columns - 1) * column;
    assert!(last(rows, inner, a_row, a_column) < a.len());
    assert!(last(inner, columns, b_row, b_column) < b.len());
    assert!(columns <= output_row && last(rows, columns, output_row, 1) < output.len());
    // SAFETY: every element is inside its slice, as asserted above, and no two elements of the output are the same.
    unsafe {
        matrixmultiply::sgemm(
            rows,
            inner,
            columns,
            scale,
            a.as_ptr(),
            a_row as isize,
            a_column as isize,
            b.as_ptr(),
            b_row as isize,
            b_column as isize,
            1.0,
            output.as_mut_ptr(),
            output_row as isize,
            1,
        );
    }
}

struct Norm {
    scale: Vec<f32>,
    bias: Vec<f32>,
}

impl Norm {
    fn run(&self, values: &mut [f32]) {
        let size = self.scale.len();
        for row in values.chunks_exact_mut(size) {
            let mean = row.iter().sum::<f32>() / size as f32;
            let variance = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / size as f32;
            let factor = (variance + 1e-12).sqrt().recip();
            for ((v, scale), bias) in row.iter_mut().zip(&self.scale).zip(&self.bias) {
                *v = (*v - mean) * factor * scale + bias;
            }
        }
    }
}

struct Layer {
    query: Linear,
    key: Linear,
    value: Linear,
    joined: Linear,
    attention_norm: Norm,
    up: Linear,
    down: Linear,
    norm: Norm,
}

impl Layer {
    fn run(&self, values: &mut [f32], heads: usize) {
        let size = self.query.inputs;
        let (rows, width) = (values.len() / size, size / heads);
        let (query, key, value) = (self.query.run(values), self.key.run(values), self.value.run(values));
        let mut attended = vec![0.0; values.len()];
        let mut weights = vec![0.0; rows * rows];
        for head in 0..heads {
            let at = head * width;
            weights.fill(0.0);
            let scale = (width as f32).sqrt().recip();
            multiply((rows, width, rows), (&query[at..], size, 1), (&key[at..], 1, size), scale, &mut weights, rows);
            weights.chunks_exact_mut(rows).for_each(softmax);
            multiply((rows, rows, width), (&weights, rows, 1), (&value[at..], size, 1), 1.0, &mut attended[at..], size);
        }
        add(values, &self.joined.run(&attended));
        self.attention_norm.run(values);
        let mut inner = self.up.run(values);
        gelu(&mut inner);
        add(values, &self.down.run(&inner));
        self.norm.run(values);
    }
}

fn add(values: &mut [f32], more: &[f32]) {
    for (value, more) in values.iter_mut().zip(more) {
        *value += more;
    }
}

pub fn softmax(values: &mut [f32]) {
    let most = values.iter().copied().fold(f32::MIN, f32::max);
    for value in values.iter_mut() {
        *value = exp(*value - most);
    }
    let sum = values.iter().sum::<f32>().recip();
    for value in values {
        *value *= sum;
    }
}

/// For `x` up to 0, precise to five digits. Unlike the one in the standard library, the compiler can do several at once.
fn exp(x: f32) -> f32 {
    let x = x.max(-87.0) * std::f32::consts::LOG2_E;
    let whole = (x - 0.5) as i32;
    let x = (x - whole as f32) * std::f32::consts::LN_2;
    let power = 1.0 + x * (1.0 + x * (0.5 + x * (1.0 / 6.0 + x * (1.0 / 24.0 + x * (1.0 / 120.0 + x / 720.0)))));
    power * f32::from_bits(((whole + 127) << 23) as u32)
}

fn gelu(values: &mut [f32]) {
    const RANGE: f32 = 6.0;
    const STEPS: f32 = 256.0;
    static TABLE: LazyLock<Vec<f32>> = LazyLock::new(|| {
        (0..=(2.0 * RANGE * STEPS) as usize + 1)
            .map(|i| {
                let x = f64::from(i as f32 / STEPS - RANGE);
                (x * normal_share(x)) as f32
            })
            .collect()
    });
    let table = TABLE.as_slice();
    for value in values {
        if *value >= RANGE {
            continue;
        }
        let at = (value.max(-RANGE) + RANGE) * STEPS;
        let index = at as usize;
        *value = table[index] + (table[index + 1] - table[index]) * (at - index as f32);
    }
}

/// The share of a normal distribution below `x`, by its series.
fn normal_share(x: f64) -> f64 {
    let (mut term, mut sum) = (x, x);
    for n in 1..200 {
        term *= x * x / f64::from(2 * n + 1);
        sum += term;
    }
    0.5 + sum * (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// The answers for one word, as probabilities.
pub struct Answer {
    /// Keep, delete, replace.
    pub action: [f32; 3],
    pub case: [f32; CASES],
    pub closing: [f32; CLOSING.len()],
    pub opening: [f32; OPENING.len()],
    /// The missing word before it. The first means none.
    pub insert: Vec<f32>,
    word: Vec<f32>,
}

pub struct Network {
    pub subwords: Subwords,
    pub words: Vec<&'static str>,
    pub inserts: Vec<&'static str>,
    heads: usize,
    embeddings: Packed,
    positions: Packed,
    norm: Norm,
    layers: Vec<Layer>,
    join: Linear,
    action: Linear,
    case: Linear,
    closing: Linear,
    opening: Linear,
    insert: Linear,
    word: Linear,
    vocabulary: Packed,
    vocabulary_bias: Vec<f32>,
}

/// Longer texts are read in parts, because the network learned from texts of up to about this length.
const PART: usize = 128;
/// How much of its surroundings each part sees.
const OVERLAP: usize = 28;

impl Network {
    /// The one that comes with Bao.
    pub fn built_in() -> Self {
        Self::new(include_bytes!("../../data/tagger.bin"))
    }

    /// Reads what `export.py` wrote.
    pub fn new(data: &'static [u8]) -> Self {
        let mut reader = Reader(data);
        let text = reader.text();
        let mut lists = text.split("\n\n");
        let mut list = || lists.next().expect("a list").split('\n');
        let subwords = Subwords::new(list().map(|line| {
            let (piece, score) = line.split_once('\t').expect("a score");
            (piece.to_owned(), score.parse().expect("a number"))
        }));
        let words = list().collect();
        let inserts = std::iter::once("").chain(list()).collect();
        let (layers, heads) = (reader.number(), reader.number());
        Self {
            subwords,
            words,
            inserts,
            heads,
            embeddings: reader.packed(),
            positions: reader.packed(),
            norm: reader.norm(),
            layers: (0..layers)
                .map(|_| Layer {
                    query: reader.linear(),
                    key: reader.linear(),
                    value: reader.linear(),
                    joined: reader.linear(),
                    attention_norm: reader.norm(),
                    up: reader.linear(),
                    down: reader.linear(),
                    norm: reader.norm(),
                })
                .collect(),
            join: reader.linear(),
            action: reader.linear(),
            case: reader.linear(),
            closing: reader.linear(),
            opening: reader.linear(),
            insert: reader.linear(),
            word: reader.linear(),
            vocabulary: reader.packed(),
            vocabulary_bias: reader.numbers(),
        }
    }

    /// An answer for each word, or `None` as soon as nobody waits for them any more.
    pub fn answers(&self, input: &Input, is_wanted: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Answer>> {
        let parts = parts(input);
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
        let mut answers = Vec::with_capacity(input.ends.len());
        for parts in parts.chunks(threads) {
            let done: Vec<Option<Vec<Answer>>> = std::thread::scope(|scope| {
                let running: Vec<_> =
                    parts.iter().map(|part| scope.spawn(move || self.part(input, part, is_wanted))).collect();
                running.into_iter().map(|thread| thread.join().ok().flatten()).collect()
            });
            for part in done {
                answers.extend(part?);
            }
        }
        Some(answers)
    }

    fn part(&self, input: &Input, part: &Part, is_wanted: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Answer>> {
        let ids = std::iter::once(super::BEGIN)
            .chain(input.subwords[part.from..part.to].iter().copied())
            .chain(std::iter::once(super::END));
        let size = self.embeddings.columns;
        let mut values = Vec::with_capacity((part.to - part.from + 2) * size);
        for (position, id) in ids.enumerate() {
            values.extend(self.embeddings.row(id as usize).zip(self.positions.row(position)).map(|(a, b)| a + b));
        }
        self.norm.run(&mut values);
        for layer in &self.layers {
            if !is_wanted() {
                return None;
            }
            layer.run(&mut values, self.heads);
        }

        let mut ends = Vec::with_capacity(part.words.len() * 2 * size);
        for &(first, last) in &input.ends[part.words.clone()] {
            for end in [first, last] {
                ends.extend_from_slice(&values[(end as usize - part.from + 1) * size..][..size]);
            }
        }
        let mut joined = self.join.run(&ends);
        gelu(&mut joined);
        let [action, case, closing, opening, insert] =
            [&self.action, &self.case, &self.closing, &self.opening, &self.insert].map(|head| {
                let mut answers = head.run(&joined);
                answers.chunks_exact_mut(head.outputs).for_each(softmax);
                answers
            });
        let word = self.word.run(&joined);
        let row =
            |all: &[f32], i: usize| all[i * all.len() / part.words.len()..][..all.len() / part.words.len()].to_vec();
        let fixed = "one answer per choice";
        Some(
            (0..part.words.len())
                .map(|i| Answer {
                    action: row(&action, i).try_into().expect(fixed),
                    case: row(&case, i).try_into().expect(fixed),
                    closing: row(&closing, i).try_into().expect(fixed),
                    opening: row(&opening, i).try_into().expect(fixed),
                    insert: row(&insert, i),
                    word: row(&word, i),
                })
                .collect(),
        )
    }

    /// The most likely words with their probabilities, best first.
    pub fn choices(&self, answer: &Answer, count: usize) -> Vec<(&'static str, f32)> {
        let mut scores: Vec<f32> =
            self.vocabulary_bias.iter().enumerate().map(|(i, b)| self.vocabulary.dot(i, &answer.word) + b).collect();
        softmax(&mut scores);
        let mut order: Vec<usize> = (0..scores.len()).collect();
        let by_score = |a: &usize, b: &usize| scores[*b].total_cmp(&scores[*a]);
        order.select_nth_unstable_by(count, by_score);
        order.truncate(count);
        order.sort_by(by_score);
        order.into_iter().map(|i| (self.words[i], scores[i])).collect()
    }
}

/// Subwords to read, and the words to answer for.
struct Part {
    from: usize,
    to: usize,
    words: std::ops::Range<usize>,
}

fn parts(input: &Input) -> Vec<Part> {
    let end = input.subwords.len() - 1;
    let mut parts = Vec::new();
    let mut first = 0;
    while first < input.ends.len() {
        // Starts and stops between two words.
        let start_of = |word: usize| if word == 0 { 1 } else { input.ends[word - 1].1 as usize + 1 };
        let begin = input.ends[first].0 as usize;
        let from = start_of(input.ends.partition_point(|&(start, _)| (start as usize) + OVERLAP < begin));
        let is_last = end <= from + PART;
        let to = if is_last {
            end
        } else {
            start_of(input.ends.partition_point(|&(_, last)| (last as usize) < from + PART))
                .max(input.ends[first].1 as usize + 1)
        };
        let next = if is_last {
            input.ends.len()
        } else {
            input.ends.partition_point(|&(_, last)| last as usize + OVERLAP < to).max(first + 1)
        };
        parts.push(Part { from, to, words: first..next });
        first = next;
    }
    parts
}

struct Reader(&'static [u8]);

impl Reader {
    fn take(&mut self, length: usize) -> &'static [u8] {
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        taken
    }

    fn number(&mut self) -> usize {
        u32::from_le_bytes(self.take(4).try_into().expect("four bytes")) as usize
    }

    fn text(&mut self) -> &'static str {
        let length = self.number();
        std::str::from_utf8(self.take(length)).expect("a text")
    }

    fn numbers(&mut self) -> Vec<f32> {
        let count = self.number();
        self.take(count * 4).as_chunks().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect()
    }

    fn packed(&mut self) -> Packed {
        let columns = self.number();
        let scales = self.numbers();
        let values = self.take(scales.len() * columns);
        // SAFETY: both are one byte, and every byte is a valid i8.
        let values = unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), values.len()) };
        Packed { columns, scales, values }
    }

    fn linear(&mut self) -> Linear {
        let packed = self.packed();
        let outputs = packed.scales.len();
        let weights = (0..outputs).flat_map(|row| packed.row(row)).collect();
        Linear { inputs: packed.columns, outputs, weights, bias: self.numbers() }
    }

    fn norm(&mut self) -> Norm {
        Norm { scale: self.numbers(), bias: self.numbers() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text of words with this many subwords each.
    fn input(sizes: &[usize]) -> Input {
        let mut input = Input { subwords: vec![0], ..Input::default() };
        for &size in sizes {
            let first = input.subwords.len() as u16;
            input.subwords.resize(input.subwords.len() + size, 7);
            input.ends.push((first, first + size as u16 - 1));
        }
        input.subwords.push(1);
        input
    }

    #[test]
    fn parts_answer_for_every_word_once_and_see_what_is_around_it() {
        for sizes in [vec![], vec![1], vec![1; 127], vec![1; 128], vec![1; 129], vec![3; 400], vec![12; 90]] {
            let input = input(&sizes);
            let parts = parts(&input);
            let answered: Vec<usize> = parts.iter().flat_map(|part| part.words.clone()).collect();
            assert_eq!(answered, (0..sizes.len()).collect::<Vec<_>>());
            for part in parts {
                assert!(part.to - part.from <= PART);
                let (first, last) = (input.ends[part.words.start].0, input.ends[part.words.end - 1].1);
                assert!(part.from <= first as usize && (last as usize) < part.to);
                assert!(part.from == 1 || first as usize - part.from >= OVERLAP - 12);
                assert!(part.to == input.subwords.len() - 1 || part.to - last as usize >= OVERLAP - 12);
            }
        }
    }

    #[test]
    fn fast_functions_are_precise() {
        for i in -2000..=0 {
            let x = i as f32 / 100.0;
            assert!((exp(x) / x.exp() - 1.0).abs() < 1e-5, "exp({x})");
        }
        let mut values = [-9.0, -1.0, 0.0, 0.5, 2.0, 7.0];
        gelu(&mut values);
        for (value, expected) in values.iter().zip([0.0, -0.158_655, 0.0, 0.345_731, 1.954_5, 7.0]) {
            assert!((value - expected).abs() < 1e-4, "{value} {expected}");
        }
    }
}
