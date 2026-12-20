/// One group of games: the value of each chosen dimension, in the order set
/// by dimensions.toml. Every value is stored as text.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Key(pub Vec<String>);

#[derive(Clone, Debug, Default)]
pub struct Counter {
    pub games: u64,
    pub white_wins: u64,
    pub black_wins: u64,
    pub draws: u64,
}
impl Counter {
    pub fn add_result(&mut self, result: &str) {
        self.games += 1;
        match result {
            "1-0" => self.white_wins += 1,
            "0-1" => self.black_wins += 1,
            "1/2-1/2" => self.draws += 1,
            _ => {}
        }
    }
}
