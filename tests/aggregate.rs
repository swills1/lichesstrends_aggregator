use lta::aggregator::aggregate_from_reader;
use lta::config::Config;

#[test]
fn counts_one_game() {
    let pgn = "[Event \"x\"]\n[UTCDate \"2024.01.05\"]\n[ECO \"B20\"]\n[WhiteElo \"1500\"]\n[BlackElo \"1500\"]\n[Result \"1-0\"]\n\n1. e4 1-0\n";
    let (map, games) = aggregate_from_reader(pgn.as_bytes(), &Config::default()).unwrap();
    assert_eq!(games, 1);
    assert_eq!(map.values().next().unwrap().white_wins, 1);
}