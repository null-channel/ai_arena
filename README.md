# ai_arena
A place for AI's to test their metal against each other in 'the arena'

## Benchmark inputs and the private submodule

Arena runs out of the box on the small public inputs in [examples/](examples/). The test suite uses the same files, so `cargo test` needs nothing else.

The real benchmark inputs are kept in a separate [private repository](https://github.com/null-channel/ai_arena_benchmarks), pinned here as the `test_data/` submodule. A plain `git clone` leaves `test_data/` empty and Arena falls back to the examples. With access to the private repository, fetch it with:

```bash
git submodule update --init
```

After editing private inputs, commit and push inside `test_data/`, then commit the updated `test_data` pointer in Arena.

## Concept
An arena where different AI agents can compete against each other in various games or challenges.

**Current Games:**
- Tic-Tac-Toe
- Rock-Paper-Scissors
- Connect Four
- Chess
- Checkers
- Battleship
- TODO: Maze (who can escape the fastest/fewest turns)

## Features
- Modular design to easily add new games and AI agents. The initial engine supports turn-based games.
- Support for OpenAI, OpenRouter, Anthropic, Gemini, and Ollama (API and self-hosted).
- **CLI** subcommands: `run`, `batch`, `serve`, `secrets`
- **HTMX web UI**: served directly by the Rust server at `/` with no npm build step
- CSV batch runner with per-row agent configuration
- Turn-by-turn statistics and formatted tables
- DuckDB run history for CLI, CSV, and web-launched games

## Usage

### Subcommands

```bash
ai_arena run --help      # single game from CLI
ai_arena batch --help    # CSV batch
ai_arena replay --help   # replay a persisted match
ai_arena serve --help    # HTTP + WebSocket server
ai_arena secrets --help  # manage ~/.config/ai_arena/secrets.toml
```

### Benchmark inputs

All six tools read from one input root. Arena uses `test_data/` when the private submodule is checked out and [examples/](examples/) otherwise, looking in the working directory first and then in the checkout. The server prints the root it chose at startup. Set `ARENA_INPUTS_DIR` to use your own root with the same layout. An explicit per-tool setting takes precedence.

| Tool | Input under the root | Per-tool setting |
| --- | --- | --- |
| Game batches | [games/](examples/games/) — CSV schedules | `batch --test-file` accepts an explicit path or a filename under `games/`. A file in the working directory takes precedence. |
| SpeedBench | [speedbench/](examples/speedbench/) — `generated/` and `human/`, each holding `*.json` task arrays | `ARENA_SPEEDBENCH_TASKS` (directory) |
| CodeBench | [codebench/](examples/codebench/) — `generated/` and `human/`, one `<task-id>/` with `task.txt` and `checks.json` per task | `ARENA_CODEBENCH_TASKS` (directory) |
| KubeBench | [kubebench/tasks/](examples/kubebench/tasks) — `generated/` and `human/`, one JSON file per task | `ARENA_KUBEBENCH_TASKS` (directory) |
| Tool Calling | [toolbench/](examples/toolbench) — `tools/` and `test_cases/`, which holds `generated/` and `human/` | `ARENA_TOOLBENCH_DATA` (directory) |
| Turing Test | [turing/](examples/turing) — sample metadata and media by modality | `ARENA_TURING_CONTENT` (directory) |

The links above go to the public examples, which show each format. The private repository uses the same layout.

#### Test origins

SpeedBench, CodeBench, KubeBench and Tool Calling each have two test origins:

- **generated** — tests produced by a tool or a model, in the suite's `generated/` folder.
- **human** — tests a person wrote by hand, in the suite's `human/` folder. Tools never write there.

The folder a file sits in decides its origin. Never put the origin in the file. A missing or empty origin folder simply has no tests; a suite is an error only when neither folder has any. Test IDs must be unique across both folders of a suite. Each page lets you select tests by origin, and run results record the origin of each test. Results saved before origins existed load as generated.

To add a hand-written test, copy an example from the suite's `generated/` folder into its `human/` folder, give it a new ID and edit it. The `README.md` in each `human/` folder is ignored.

### Running a Single Game

```bash
ai_arena run \
  --game-name TicTacToe \
  --agent-one-kind OpenAI \
  --agent-one-model gpt-5.4 \
  --agent-one-temp 0.7 \
  --agent-one-seed 42 \
  --agent-two-kind Ollama \
  --agent-two-model llama3 \
  --agent-two-temp 0.7 \
  --agent-two-seed 43 \
  --repetitions 1 \
  --db-path ai_arena.duckdb
```

### Player reasoning

Choose **Reasoning** beside the model in a game or under **Admin → Agents** to save a player preset. The choices depend on the provider and model. **Provider default** leaves the reasoning parameter unset. Under **Advanced settings**, **Max output tokens** caps each move, including thinking tokens when the provider counts them as output.

For example, pass `--agent-one-reasoning high --agent-one-max-output-tokens 4096` when running GPT-5.4. The same flags accept `agent-two` for the other seat. JSON agent configurations and saved TOML presets use `reasoning` and `max_output_tokens`. Both fields are optional.

For Claude Haiku 4.5, Arena translates low, medium, and high into thinking budgets of 1,024, 4,096, and 8,192 tokens. An explicit output cap must leave room for the reply. On Claude, selecting adaptive reasoning gives each move an 8,192-token default cap. With a manual thinking budget, the default cap leaves another 1,024 tokens for the reply.

### Running Batch Games (CSV)

```bash
ai_arena batch --test-file test_batch.csv --db-path ai_arena.duckdb
```

Agent kinds in CSV: `OpenAI`, `OpenRouter`, `Anthropic`, `Gemini`, `Ollama`.

For a larger local run, `examples/games/demo_bulk_run.csv` schedules 195 matches across every game. It uses `llama3` through Ollama at `http://localhost:11434`, so start Ollama and make that model available first. The batch runner records every match in DuckDB and executes CSV rows sequentially.

```bash
ai_arena batch --test-file demo_bulk_run.csv --db-path bulk-demo.duckdb
```

Reduce the `repetitions` values in that file for a quick smoke test, or replace the two agent columns with any supported provider configuration.

### Replaying a Match

```bash
ai_arena replay <run-id> --db-path ai_arena.duckdb
```

The CLI prints each stored turn and its resulting board state. Completed runs also have a replay link in the web session list.

### Matrix Runs

Multi repeats one matchup. Matrix schedules every unordered pair of roster entries for the chosen number of matches per pair. Three agents at three matches per pair produce nine matches. The earlier roster entry plays in the first seat. Each batch supports up to 1,000 total matches and configurable concurrency. Each simulation receives its own run ID, persists its turns in DuckDB, and links to its live observer or replay page. The JSON API accepts the same configuration:

```json
POST /api/matrix
{
  "game_type": "TicTacToe",
  "agents": [/* two or more agent configurations */],
  "repetitions": 100,
  "concurrency_limit": 4
}
```

Poll `GET /api/matrix/{matrix_id}` for queued, running, completed, and failed counts.

### Bracket Runs

Bracket (`/bracket`) runs a single-elimination tournament. Roster order determines seeding and the highest seeds receive first-round byes when needed. Choose an odd best-of length for each pairing. A best of five ends as soon as one agent wins three games. Agents alternate seats between games.

Open a pairing in the bracket to see its score, watch a game, or replay a finished game. Recorded brackets remain available after a restart. All games are eligible. In a bracket, a drawn game awards one win to the agent with the lower cumulative response time for that game, including retries. If the totals are exactly equal, the higher seed wins. Other run modes keep their normal draw rules.

### Web Server

Start the API and HTMX UI from one Rust process:

```bash
ai_arena serve --host 127.0.0.1 --port 3000 --db-path ai_arena.duckdb
```

When binding beyond localhost, set `--auth-token` (or `AI_ARENA_AUTH_TOKEN`) and send `Authorization: Bearer <token>` to every route except `/api/health`.

The HTMX form is seeded from the same agent flags used by `run`, so you can start the server with your preferred defaults:

```bash
ai_arena serve \
  --game-name ConnectFour \
  --agent-one-kind open-ai \
  --agent-one-model gpt-5.4 \
  --agent-two-kind ollama \
  --agent-two-model qwen3.6:latest \
  --agent-two-api-endpoint http://localhost:11434
```

Form changes are cached in memory while the server is running and reused as defaults for the next game.

Open `http://127.0.0.1:3000/` to choose Single, Multi, or Matrix. All three modes accept custom model names. The provider and model determine which settings appear. For example, Ollama exposes its endpoint and temperature, while Anthropic uses the model’s sampling defaults. Axum serves the UI and its assets directly.

### Practice and recorded runs

The **Save results** checkbox in the navigation menu starts unchecked on every server launch. Leave it unchecked for **Practice** (green), or check it for **Recorded** (red). The setting is shared across browser tabs. Each game, batch, SpeedBench run, Tool Calling benchmark, KubeBench run, and Turing Test round keeps the setting it started with.

Practice games and benchmark reports stay in memory. Practice rounds reveal their votes on screen. Only saved runs contribute to saved history, game rankings, and viewer standings. Tool Calling uses the runner’s `--no-save` option for practice runs. Select **Offline mock** separately when you want to avoid model calls.

### SpeedBench

Run `cargo run -- serve` and open **SpeedBench** at `/speedbench`. Choose one to eight OpenAI, OpenRouter, Anthropic, Gemini, or Ollama agents, select tasks, and set one to ten rounds. Each agent receives the same prompts in the same order, with one request in flight per agent. Up to eight SpeedBench requests run concurrently across the server. A slow or failing agent can finish independently of the others.

SpeedBench reads every `*.json` file in `generated/` and then `human/` under [its task directory](examples/speedbench/) when the setup page opens and again when a run starts, files in name order and tasks in file order. The default directory under the input root is `speedbench/`. Set `ARENA_SPEEDBENCH_TASKS` to use a different directory; it now names the directory that holds `generated/` and `human/`, not a file. Refresh the page after editing. Each run keeps its own snapshot of the selected tasks, their origins and answer keys.

Each file is a JSON array with one object per task. Give each task a unique `id` and list any group names in `groups`:

```json
{"id":"count-errors","groups":["lite","logs"],"title":"Count errors","prompt":"How many ERROR entries are in [INFO, ERROR, ERROR]? Return an integer.","expected":2}
```

Groups appear automatically. Each origin with tasks also appears as a group, `generated` or `human`, so you can select tasks by origin. These two names are reserved: a task that lists them in `groups` is rejected. When present, `lite` is selected by default. Select any combination of groups and individual tasks, or choose **All tasks**. Overlapping tasks run once per round in file order. Tasks without a `groups` field are available under **Individual tasks** and **All tasks**.

Each prompt asks for a JSON object with one `answer` field. Accuracy is the fraction of completed attempts whose JSON value matches the answer key. Incorrect or malformed replies, request errors, and 90-second timeouts each count as a miss. Median response time measures the full round trip for returned replies and excludes time waiting for an available slot.

Estimated USD equals `(input tokens × input rate + output tokens × output rate) / 1,000,000`. Blank rates use the dated standard text price shown in the console for recognized provider/model pairs. Enter both rates for custom pricing or enter zero for free inference. Estimates use provider-reported usage, include reasoning tokens reported as output, and apply a single input rate to cached and uncached tokens. Hardware costs, cache-specific discounts, and account credits can change actual spend. SpeedBench uses OpenRouter’s reported inference charge when available and falls back to the configured token rates. A request with neither a reported charge nor enough data for an estimate leaves the total unavailable. The short-context price snapshot was updated December 5, 2026. [OpenAI pricing](https://developers.openai.com/api/docs/pricing) · [Claude pricing](https://platform.claude.com/docs/en/about-claude/pricing) · [Gemini pricing](https://ai.google.dev/gemini-api/docs/pricing).

Results update as each attempt finishes. Open a task to inspect its prompt, expected answer, reply, elapsed time, token counts, and cost. **Save results** records progress under the local data directory at `ai-arena/speedbench/`, configurable with `ARENA_SPEEDBENCH_RESULTS`. Recorded runs survive restart, including completed attempts from interrupted runs. Practice runs last for the server session. Both modes call the selected models.

### CodeBench

Open **CodeBench** at `/codebench` to have an Arena agent generate a Python program and its unit tests for a chosen task. Every model receives the same prompt for a task.

Each task is a folder under `generated/` or `human/` in [the CodeBench directory](examples/codebench/) (`codebench/` under the input root, or `ARENA_CODEBENCH_TASKS`). The folder name is the task ID. It holds `task.txt`, the prompt, whose first line is the task title, and `checks.json`, the acceptance checks. The page lists the tasks grouped by origin, selects the first by default, and shows each prompt. A run records the task ID, title and origin.

The grader image is shared by all tasks, so every task must ask for `ledger.py` defining `run(commands)` and a unittest module `test_ledger.py`. Each check in `checks.json` has a `title`, a list of `commands` passed to `run`, and the `expected` result. Arena reads the selected task's prompt and checks at launch, so edits take effect on the next run, and invalid checks stop the launch. To add a hand-written task, create `human/<task-id>/` with both files. Build the local grader image once from the Arena checkout, then start the server:

```bash
docker build -t ai-arena-codebench:v1 docker/codebench
cargo run -- serve
```

Choose an agent and a task, and select **Generate and score**. The run page shows both source files, physical and nonblank/noncomment line counts, function and class counts, Ruff lint findings, and unit test results. Coverage shows how many executable lines in `ledger.py` the model's own tests exercised, with the missing line numbers. The automated correctness score is the number of acceptance checks passed. Code size and coverage are descriptive metrics.

Under **Your review**, write your notes and optionally give the code a quality rating from 1 to 5. You can return to the run and edit the review. Enable **Save results** before launching to persist the source, automated score, and timestamped review together in the run's JSON report. Recorded runs appear in CodeBench history after a restart. Practice runs and reviews last for the server session. Reports default to the local data directory under `ai-arena/codebench/`; set `ARENA_CODEBENCH_RESULTS` to choose another directory.

The Arena server needs access to Docker and the built image. Each grading stage gets a fresh, time-limited container with a read-only root filesystem, no host mounts or network, and a small writable temporary directory. The image contains Python, Ruff, and coverage.py. Generated programs use the standard library.

### KubeBench

Open **KubeBench** at `/kubebench`, choose an agent, and select a task, all tasks of one origin, or the full catalog. The machine running Arena needs a running Docker daemon and `kind` and `kubectl` on its PATH. Arena creates a fresh kind cluster for each task, seeds its `benchmark` namespace, and gives the agent the task prompt and observed resources. After the agent submits one structured action, Arena grades the live state and deletes the cluster. Setup and cleanup are visible on the run page.

**Matrix** (`/kubebench/matrix`) runs every selected agent against every checked task once. **All generated tasks** and **All human tasks** check or clear the tasks of one origin. Two agents and three tasks produce six runs. The server processes one pairing at a time per matrix and keeps going when you close the tab. Open a cell in the results table to see the action and grading evidence.

**Run history** (`/kubebench/history`) lists Single and Matrix runs, newest first. Practice runs are visible for the current server session. With **Save results** checked at launch, matrix progress is saved as the run proceeds. If the server stops, the history entry shows the interrupted matrix and the results recorded so far.

#### Private task catalog

Edit private tasks in `test_data/kubebench/tasks/generated/` or `test_data/kubebench/tasks/human/` and commit them inside the submodule. To use another directory, set `ARENA_KUBEBENCH_TASKS` before starting the server. It names the directory that holds `generated/` and `human/`. The picker reloads the catalog when opened, and each run takes a snapshot of its selected definitions at launch. To try the public example on its own, run this from the checkout:

```bash
ARENA_KUBEBENCH_TASKS="$PWD/examples/kubebench/tasks" cargo run -- serve
```

Each task is one JSON file in `generated/` or `human/`. Its filename without the extension is the task ID, unique across both folders. Use letters, digits, hyphens or underscores. The ID `all` selects the full catalog. The picker shows each task's origin, and the run page shows it for each result. To add a hand-written task, put its file in `human/`. Start with [the public example](examples/kubebench/tasks/generated/example-quota.json).

| Field | Meaning |
| --- | --- |
| `title`, `prompt` | Picker label and the instruction sent to the agent |
| `cluster.workers` | Number of worker nodes in addition to one control plane, from zero (default) to three |
| `resources` | Kubernetes manifests for Deployments, Services, Pods and ResourceQuotas. Omit `metadata.namespace`. For a fixture container, `$KUBEBENCH_PAUSE_IMAGE` selects the kind node’s sandbox image. |
| `checks` | All checks must pass. A `field` check compares a JSON pointer on a named observed resource to `equals`. A `ready_endpoints` check matches a Service’s ready endpoint identities to the Pods with the specified `pod_labels`. |

The agent can scale a Deployment (0–5 replicas), update a Service’s `app` or `track` selector, or set a `configmaps`, `pods` or `services` quota (0–10). Field checks use the same observations the agent receives: `desired`, `available` and `podLabels` for Deployments, `selector` for Services, `hard` for quotas, `labels` and `uid` for Pods, and `service` and `endpoints` for EndpointSlices.

Practice reports stay in memory. With **Save results** checked, reports go to the local data directory under `ai-arena/kubebench/` (normally `~/.local/share/ai-arena/kubebench/` on Linux). Set `ARENA_KUBEBENCH_RESULTS` to change the directory. If the Arena process is killed during a task, its run-specific `kb-…` cluster can remain. Use `kind get clusters` to identify it and `kind delete cluster --name <name>` to remove it.

### Tool Calling

Open **Tool Calling** at `/toolbench`. Choose a provider and then a model to add it to a comparison. Choose **Custom model** to add a model once or save it to the picker for future runs. **Edit model IDs** accepts a pasted list of `provider:model` names. Select **Offline mock** to exercise the runner without provider calls. An empty group filter selects the whole dataset. **Test origin** runs all tests, only generated tests, or only hand-written tests; it passes `--origin` to the runner, and the run page and history show it beside the group filter. Arena refuses an origin whose folder has no test cases. Under **Key profiles**, choose a named Toolbench key for the run or select a different key for each provider. Adding a model selects the first key whose name starts with its provider, ignoring case. You can override that choice or select **Use run default**. Unattended runs require credentials that toolbench can read without prompting.

Each launch runs the sibling `toolbench run` with uploads disabled. Open a run to see progress, per-model accuracy and failure counts, and the expected and selected tools for each case. Benchmark history survives server restarts.

| Server environment variable | Default |
| --- | --- |
| `ARENA_TOOLBENCH_MODELS` | User config directory under `ai_arena/toolbench-models.toml` (on Linux, `~/.config/ai_arena/toolbench-models.toml` by default) |
| `ARENA_TOOLBENCH_BIN` | Sibling `../tool_call_tests/target/{release,debug}/toolbench`, then `toolbench` on PATH |
| `ARENA_TOOLBENCH_DATA` | `toolbench/` under the input root, containing `tools/` and `test_cases/` (with `generated/` and `human/`) |
| `ARENA_TOOLBENCH_RESULTS` | User-local data directory under `ai-arena/toolbench/` (on Linux, `~/.local/share/ai-arena/toolbench/` by default) |

The picker starts with Arena presets. **Save & add** writes the full list to the local TOML file. You can also edit its `models` array directly. Presets are model IDs for the runner’s providers. Availability depends on provider access or which Ollama models are installed.

Build the runner in its own checkout with `cargo build --bin toolbench` if needed. Keep the dataset external. Each run gets its own external directory for its report, call log, runner diagnostics and local bundle. Arena's game database stores game results only.

### Twitch Turing Test

Start the shared Twitch Interactions service from the Arena checkout with `../twitch-interactions/quickstart.sh`. On the machine running that service, put `TC_USERNAME` and `TC_PASSWORD` (a Twitch OAuth access token) in `~/.twitch_chat`. You can also set `TC_CHANNEL` there. The service reads the file at startup and accepts plain or `export` assignments. Environment variables override the corresponding file values.

In Arena, open **Turing Test → Round setup → Twitch connection**. Enter the service URL as seen from the Arena server. **Test connection** checks the channel and event feed. **Save URL** stores the address in the Arena configuration directory under `ai_arena/turing-chat.toml` for future rounds. A round in progress keeps its original connection.

Choose a sample and set review and voting times. Put **Audience screen** (`/turing/screen`) on stream or in OBS. When the countdown changes from **Review** to **Vote**, viewers can type `!vote human` or `!vote ai`. The last valid choice from each Twitch user ID within the voting window counts. At reveal, the screen shows the source, vote totals, and chat’s verdict.

**Viewer standings** (`/turing/scores`) ranks accuracy across completed rounds, with highest-first and lowest-first views. Ties use participation then login. Viewers who skip a round receive no score for it. Completed results survive restarts. Cancelled rounds, interrupted rounds and rounds with missing chat history do not enter the standings.

| Server environment variable | Default |
| --- | --- |
| `ARENA_TWITCH_URL` | `http://127.0.0.1:8787` (used until a service URL is saved in Arena) |
| `ARENA_TURING_CONTENT` | `turing/` under the input root, linked to the summer event content library in the checkout |
| `ARENA_TURING_RESULTS` | The local user data directory under `ai-arena/turing/`, one JSON file per scored round |

To add a sample, create a folder under `text/`, `art_visual/`, `voice/`, or `music/` in the content library. Put the media and a `metadata.json` in that folder. For example:

```json
{"id":"postcard-01","title":"Postcard","true_source":"Human","display_file":"postcard.png"}
```

Use `AI` or `Human` for the source and a neutral title for viewers. Supported files include plain text and Markdown (displayed as text), PNG, JPEG, WebP, GIF, SVG and audio. A `transcript_file` can stand in for a missing display file. The event library includes rehearsal material. Select samples with known provenance for a scored stream.

### DuckDB Run History

CLI runs and web games launched with **Save results** checked are stored in DuckDB. By default the database file is `./ai_arena.duckdb`, relative to the current working directory. Use `--db-path` on `run`, `batch`, or `serve` to choose a different file.

The web UI keeps active sessions in memory for live polling, then reads completed and failed run history back from DuckDB so previous runs remain visible after a server restart.

**HTMX routes:**
- `GET /` — single-match setup and live matches
- `GET /multi` and `GET /matrix` — setup and saved batches for each mode
- `GET /multi/{id}` and `GET /matrix/{id}` — batch progress and links to every session
- `GET /history?game=Chess` — per-game outcomes, turn counts, invalid moves, durations, and links to saved matches
- `GET /rankings?game=Chess` — model leaderboard for the selected game (defaults to Tic-tac-toe). Expand a model to see its record against each opponent.
- `POST /games/start` — create and launch a game from a form
- `POST /games/defaults` — cache form defaults in memory
- `GET /games` — session list fragment
- `GET /games/{id}` — game observation page
- `GET /games/{id}/fragment` — game status/result fragment
- `GET /games/{id}/replay` — step through a persisted match

**API routes:**
- `GET /api/health` — liveness
- `GET /api/games` — list active sessions and persisted completed/error runs
- `POST /api/games` — create session (JSON: `game_type`, `agents`)
- `GET /api/games/{id}` — session status
- `GET /api/runs/{id}` — persisted run details
- `GET /api/runs/{id}/events` — ordered persisted turns
- `POST /api/matrix` — start a bounded-parallel matrix job
- `GET /api/matrix/{id}` — matrix progress and child run IDs
- `POST /api/bracket` — start a tournament with `game_type`, `agents`, odd `best_of`, and optional `concurrency_limit`
- `GET /api/bracket/{id}` — rounds, pairings, scores, and child run IDs
- `GET /api/leaderboard?game=Chess` — model wins, losses, draws, turn-quality aggregates, and head-to-head records for one game. Omit `game` for combined rankings.
- `GET /api/secrets` — list secret profile names
- `WS /ws/games/{id}` — watch a pending game run

### Secrets

Open **Admin → Agents** to save a named provider, model, and settings. Choose a saved agent in Games, SpeedBench, CodeBench, or KubeBench. Each slot takes a copy, so you can adjust the settings for one run. Arena stores the presets in `~/.config/ai_arena/agents.toml` on Linux. Set `ARENA_AGENTS` to use another path.

The agent model dropdowns and Tool Calling share a TOML catalog. To customize the choices, copy [the bundled catalog](src/server/toolbench/models.toml) to `~/.config/ai_arena/toolbench-models.toml` or set `ARENA_TOOLBENCH_MODELS` to your file. Add or remove entries such as `"openai:gpt-5.4"` in its `models` array and reload the page.

A provider missing from an older catalog gets its bundled choices. The bundled OpenRouter shortlist includes Qwen4 35B-A3B, Kimi K3.1 Pro, DeepSeek V4 Pro 0813, Gemma 4 31B Instruct, and Amazon Ergo 1.0. Both pickers read that list locally.

For OpenRouter, store your key as `openrouter.default.api_key` in **Admin → Secrets** or set `OPENROUTER_API_KEY` on the Arena server. In **Admin → New agent**, choose **OpenRouter** and a model. Leave **Inference host** blank for automatic routing or enter a provider slug such as `groq` for a model that host serves. A pinned request fails if its host is unavailable. SpeedBench records the serving provider and reported charge in the task details. [OpenRouter routing](https://openrouter.ai/docs/guides/routing/provider-selection) · [Usage accounting](https://openrouter.ai/docs/cookbook/administration/usage-accounting)

Open **Admin → Secrets** to add, rename, or delete stored Arena secrets. Changes appear in the game and KubeBench dropdowns immediately. The page shows key names only. For remote administration, configure Arena’s bearer token. Tool Calling uses Toolbench’s separate named keys.

Profiles live in `~/.config/ai_arena/secrets.toml` (see `plans/secret-configuration-separation.md`).

```bash
ai_arena secrets get openai.default.api_key
ai_arena secrets set my.key value
ai_arena secrets encrypt
```

Use `--agent-one-secret-profile` / `--agent-two-secret-profile` on `run`, or `secret_profile` in CSV / web POST body.

### CSV File Format

| Column | Required | Description |
|--------|----------|-------------|
| `game_name` | Yes | `TicTacToe`, `RockPaperScissors`, `ConnectFour`, `Chess`, `Checkers`, `Battleship` |
| `agent_one_kind` | Yes | `OpenAI`, `OpenRouter`, `Anthropic`, `Gemini`, `Ollama` |
| `agent_one_model` | Yes | Model name |
| `agent_one_reasoning` | No | Model-specific effort or thinking switch |
| `agent_one_max_output_tokens` | No | Positive per-move output limit |
| `agent_one_temp` | No | Default 0.7 |
| `agent_one_seed` | No | Default 0 |
| `agent_one_secret_profile` | No | Profile from secrets file |
| `agent_one_inference_host` | No | OpenRouter provider slug for pinned routing |
| `agent_one_api_endpoint` | No | Ollama base URL |
| `agent_two_*` | Yes/No | Same as agent one |
| `repetitions` | No | Default 1 |
| `description` | No | Free text |

Example:

```csv
game_name,agent_one_kind,agent_one_model,agent_one_temp,agent_one_seed,agent_two_kind,agent_two_model,agent_two_temp,agent_two_seed,repetitions,description
TicTacToe,OpenAI,gpt-5.4,0.7,42,Gemini,gemini-2.0-flash,0.7,43,1,OpenAI vs Gemini
```

### Output Format

When running games from the CLI, you get a summary, turn-by-turn table, and per-player stats (see existing table output in `src/games/display.rs`).

## Environment Variables

If no secrets file is configured, API keys can fall back to environment variables:

```bash
export OPENAI_API_KEY="your-openai-key"
export ANTHROPIC_API_KEY="your-anthropic-key"
export GEMINI_API_KEY="your-gemini-key"
export OLLAMA_BASE_URL="http://localhost:11434"
```

## Custom Prompt Files

Use `--agent-one-prompt-file` or `--agent-two-prompt-file` on `run`/`serve`, or the matching `agent_one_prompt_file` / `agent_two_prompt_file` CSV columns. The file contents are appended to that agent’s system guidance at runtime. Only the path is saved in run history, so keep credentials out of prompt files.

The web form also accepts a prompt-file path for each agent. The control room includes a DuckDB-backed leaderboard that aggregates completed run history without exposing secret values or prompt contents.

## Roadmap

See `plans/ai-arena-roadmap.md` and `TODOS.md` for HTMX UI, persistence/replay, game matrix, and parallel runs.

## Open Questions
- Do we want an "allow cheating" mode where AIs can break rules or call each other out?
