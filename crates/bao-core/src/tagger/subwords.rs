use std::collections::HashMap;

/// Splits words into the pieces the network knows, choosing the most likely split.
pub struct Subwords {
    pieces: HashMap<String, (u16, f32)>,
    longest: usize,
}

const UNKNOWN_SCORE: f32 = -30.0;

impl Subwords {
    /// Pieces with their ln probabilities. The position is the number of the piece.
    pub fn new(pieces: impl IntoIterator<Item = (String, f32)>) -> Self {
        let pieces: HashMap<String, (u16, f32)> =
            pieces.into_iter().enumerate().map(|(i, (piece, score))| (piece, (i as u16, score))).collect();
        let longest = pieces.keys().map(|piece| piece.chars().count()).max().unwrap_or(1);
        Self { pieces, longest }
    }

    pub fn find(&self, piece: &str) -> Option<u16> {
        self.pieces.get(piece).map(|(id, _)| *id)
    }

    pub fn split(&self, word: &str) -> Vec<u16> {
        let bounds: Vec<usize> = word.char_indices().map(|(i, _)| i).chain([word.len()]).collect();
        let length = bounds.len() - 1;
        let mut best = vec![(f32::MIN, 0, super::UNKNOWN); length + 1];
        best[0].0 = 0.0;
        for end in 1..=length {
            for start in end.saturating_sub(self.longest)..end {
                let (id, score) = match self.pieces.get(&word[bounds[start]..bounds[end]]) {
                    Some(&found) => found,
                    None if end - start == 1 => (super::UNKNOWN, UNKNOWN_SCORE),
                    None => continue,
                };
                let score = best[start].0 + score;
                if score > best[end].0 {
                    best[end] = (score, start, id);
                }
            }
        }
        let mut pieces = Vec::new();
        let mut at = length;
        while at > 0 {
            pieces.push(best[at].2);
            at = best[at].1;
        }
        pieces.reverse();
        pieces
    }
}
