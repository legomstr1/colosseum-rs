# Impresario

A Rust implementation of the classic board game [Colosseum](https://boardgamegeek.com/boardgame/27746/colosseum) by Wolfgang Kramer and Markus Lübke, designed for building and testing AI agents.

## About

In Impresario, players take on the role of Roman impresarios, producing spectacular events in their arenas to attract the most spectators. This implementation faithfully recreates the 2007 Days of Wonder base game, providing a complete game engine for running matches programmatically.

The primary goal of this project is to enable AI development and experimentation with the complex resource management, auction mechanics, and strategic planning that make Impresario a compelling game.

## Features

- **The complete 2007 base game** for 3-5 players, in any mix of people and bots
- **Browser game**: play on one screen, or online with friends through an invite link
- **Command line**: play in the terminal, or run thousands of bot-only games
- **A strong bot**, `live-input`, to play against or to measure your own bot with
- **Built for AI**: every decision is a plain value, and the engine lists the legal ones
- **Deterministic**: a seed and a list of moves rebuild any game exactly
- **Rules as data**: every cost, supply and bonus is in YAML, so variants need no code

An MCP/API layer for AI players is planned.

## Quick Start

### Playing the Game

```bash
git clone https://github.com/legomstr1/impresario.git
cd impresario

# You against two bots (seats: human, live-input; 3-5 players)
cargo run --release -p impresario-cli -- play --players human,live-input,live-input

# Bot-only simulation
cargo run --release -p impresario-cli -- sim --players live-input,live-input,live-input --games 500

# Report on a saved game: win chances and the decisions that mattered
# (add --bots to look for the bots' mistakes too)
cargo run --release -p impresario-cli -- analyze game.json

# Browser GUI, then open http://127.0.0.1:8080
cargo run --release -p impresario-web
```

Pass `--seed N` to replay a game exactly. Pass `--data <dir>` to load a modified `game_config.yml`/`events.yml`.

### Building an AI Agent

The engine is a reducer over plain data. At every decision point it gives you the legal actions, so an agent only has to choose one:

```rust
use impresario_bot_live_input::LiveInputAgent;
use impresario_engine::agent::{play_out, Agent};
use impresario_engine::{Action, Game, GameConfig};
use std::sync::Arc;

struct MyAI;

impl Agent for MyAI {
    fn name(&self) -> String { "mine".into() }
    fn choose_action(&mut self, game: &Game, legal: &[Action]) -> Action {
        // `game` is the full public state; `legal` is every legal move.
        legal[0].clone()
    }
}

let mut game = Game::new(Arc::new(GameConfig::embedded()), 3, 42).unwrap();
let mut agents: Vec<Box<dyn Agent>> =
    vec![Box::new(MyAI), Box::new(LiveInputAgent::new(1)), Box::new(LiveInputAgent::new(2))];
play_out(&mut game, &mut agents);
println!("{:?}", game.ranking());
```

Trade offers are open-ended, so `legal_actions()` doesn't list them. Build a `ProposeTrade` or `CounterTrade` yourself and validate it with `game.check(&action)`.

## Game Overview

Impresario is played over 5 rounds, with each round consisting of multiple phases:

1. **Investing** - Buy a new event program, expand the arena, purchase a season ticket, or construct an Emperor's loge
2. **Acquiring Event Asset Tokens** - Bid on batches of assets
3. **Trading Event Asset Tokens** - Buy, sell, or exchange assets with other players
4. **Producing an Event** - Move nobles, produce an event, and count the spectators
5. **Closing Ceremonies** - Award a podium, clean up the events, and donate an asset

Players must carefully manage their resources, plan ahead for future events, and adapt to the changing game state. The winner is the player who attracts the most spectators to a single event over the course of the game.

For complete rules, see the [official BoardGameGeek page](https://boardgamegeek.com/boardgame/27746/colosseum).

## Documentation

- [Online play](docs/ONLINE.md) - How online games work, and how to host your own on Cloudflare
- [CLAUDE.md](CLAUDE.md) - Architecture, design principles and rules rulings
- [Bot tuning results](tuning/live-input/RESULTS.md) - How `live-input` was tuned

## Development

You need the latest stable [Rust](https://rustup.rs).

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
```

### Project Structure

```
impresario/
├── data/
│   ├── game_config.yml     # Every rule constant: costs, supplies, bonuses, board, dice
│   └── events.yml          # The 30 event program cards
├── docs/                   # Online play
├── tuning/                 # Bot tuning scripts and logs
└── crates/
    ├── impresario-engine/  # Library: state, actions, rules reducer, agents
    ├── bots/live-input/    # The bot
    ├── impresario-session/ # Game sessions and the JSON API, shared by the front ends
    ├── impresario-cli/     # `impresario` binary: play and sim
    ├── impresario-web/     # `impresario-web` binary: local server and the browser page
    ├── impresario-wasm/    # The engine and bot in WebAssembly, to run in the browser
    └── impresario-worker/  # Cloudflare Worker for online games
```

## Contributing

Contributions are welcome, whether that's a new bot, a bug fix, tests or documentation. Open an issue to report a bug or suggest an idea.

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- Token and noble icons in the browser GUI are by Lorc, Delapouite and Cathelineau from [game-icons.net](https://game-icons.net), licensed under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)
- **Wolfgang Kramer** and **Markus Lübke** - Original game designers
- **Days of Wonder** - Original game publisher
- The board gaming community for keeping this classic alive

## Disclaimer

This is a fan-made implementation created for educational and AI research purposes. Colosseum is a trademark of Days of Wonder. This project is not affiliated with or endorsed by Days of Wonder or the original game designers.
