# GlassBet

![A Serie A match in GlassBet: probabilities, fair odds and how the estimate was built](docs/match.png)

Football and basketball analytics for **Windows**: for every match the probability and the fair odds of each
bet, for every league the rest of the season simulated from today's table. GlassBet runs on your computer,
needs no account and no API key, and keeps everything it downloads in a local archive. The backend is written
in Rust with [Tauri 2](https://tauri.app); the interface is plain HTML/CSS/JS rendered by the system WebView2.

GlassBet does not place bets and is not connected to any bookmaker: you type the odds you see, it tells you
what they are worth.

## Features

- **18 leagues.** On the first start you choose the ones to follow; those where the model has been closest to
  the results are suggested.
  - Men's football: Bundesliga, Primeira Liga, Eredivisie, Premier League, La Liga, Serie A, Ligue 1,
    Süper Lig, Super League (Greece)
  - Women's football: Women's Super League, NWSL, Liga F, Frauen-Bundesliga, Première Ligue, Serie A Femminile
  - Basketball: NBA, WNBA, EuroLeague
- **Every bet of a match.** Football: result, double chance, handicaps, goals, both teams to score, halves,
  correct score, corners, cards, scorers, extra time and combinations. Basketball: winner, spread, points,
  halves, quarters and overtime.
- **Your odds.** Click an outcome, type the odds and see the expected value. The bet slip multiplies the
  selections, computes the joint probability when they belong to the same match and suggests a stake
  (quarter Kelly).
- **The estimate, step by step.** Ratings from goals, expected goals (xG) and past odds, Elo, the market
  without the bookmaker's margin, then absences, rest, weather and motivation: each step is on the page with
  the probabilities it leads to.
- **Outrights.** 20,000 simulated seasons that start from today's table and follow the rules of each league
  (tie-breaks, play-offs, relegation, points deducted). Points today stand next to the points expected at the
  end, with the chance of every finish. When the leader is not the favourite, the page says why.
- **Backtest.** The model replayed over past seasons, each match with only the data available before it, and
  compared with the closing odds.
- **Works offline** on what is already archived. New data arrives in the background, within a daily budget
  for every source.
- **Six languages** (system language by default): English, Italian, Spanish, French, German, Portuguese.
  Light and dark theme.

![Outrights: points today, points expected and the chance of every finish](docs/outrights.png)

![An NBA game in the light theme](docs/basketball.png)

## Installation

Download one of the two files of the latest [release](../../releases/latest):

| File | What it is |
|---|---|
| `GlassBet-<version>-windows-x64-setup.exe` | Installer for the current user, no administrator rights needed |
| `GlassBet-<version>-windows-x64.exe` | Portable: a single file to run from any folder |

Requirements: Windows 10 or 11, 64-bit, with the
[WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (part of Windows 11 and of
up-to-date Windows 10; the installer downloads it when it is missing).

The files are not signed with a paid certificate, so SmartScreen warns on the first launch:
*More info* → *Run anyway*.

## Usage notes and limits

- **The first days.** The matches of the chosen leagues show up within a minute or so. Past seasons,
  statistics and players are downloaded over the following days, and the probabilities become more reliable as
  the archive grows. The *Data* page shows how far it has got.
- **Odds are typed by hand.** The list of bets follows the rules of Eplay24, an Italian bookmaker; names and
  lines can differ elsewhere.
- **Fair odds are estimates.** Over the last two seasons of men's football (6,510 matches, replayed on results
  and past odds only) the closing odds were more accurate than the model on its own (Brier score 0.568 against
  0.577), and a flat stake on every bet the model called good value would have lost 8.6%. Use GlassBet to
  understand a price, not as a source of income.
- **Women's football** has fewer sources: no past odds, and xG only for WSL, NWSL and Première Ligue.
- **Pauses.** When a source refuses a request GlassBet stops asking it for a while and goes on with the
  others.

## Privacy

GlassBet has no server, no telemetry and no account. Odds, bet slip, settings and archive stay on your computer,
in `%APPDATA%\com.glassbet.app` and `%LOCALAPPDATA%\com.glassbet.app`. *Data → Empty* deletes the downloaded data.

The app contacts only the public sources below, with a generic client name. They receive what any website
receives (your IP address and the page requested), never what you type.

| Source | What is requested |
|---|---|
| [FotMob](https://www.fotmob.com) | Fixtures, results, xG, line-ups, absences, referees |
| [football-data.co.uk](https://www.football-data.co.uk) | Results, corners, cards and odds of men's football |
| [ESPN](https://www.espn.com) | Fixtures, results, line-ups and odds; NBA and WNBA injuries and standings |
| [OpenLigaDB](https://www.openligadb.de) | Men's and women's Bundesliga |
| [Understat](https://understat.com) | Second source of xG |
| [Fantasy Premier League](https://fantasy.premierleague.com) | Availability of Premier League players |
| [Open-Meteo](https://open-meteo.com) | Weather in the city of the match |
| [EuroLeague](https://www.euroleaguebasketball.net) | EuroLeague fixtures and scores |

## Translations

The texts are in `ui/i18n/`, one file per language; English is the reference, and what a language lacks falls
back to it. To add one:

1. copy `ui/i18n/en.js` to `ui/i18n/<code>.js`, change `I18N.en` to `I18N.<code>` and translate the values,
   keeping the `{0}` placeholders;
2. add the language to `LANGS` in `ui/i18n.js` and the script to `ui/index.html`;
3. run `node --test tests/i18n.test.mjs`: it checks keys, placeholders and unused texts.

## Development

Requirements: [Rust](https://rustup.rs) 1.90 or later with the Visual Studio C++ build tools, the Tauri command
line (`cargo install tauri-cli --version "^2" --locked`) and, for the tests of the texts, Node.js 20 or later.

```powershell
.\build.ps1            # executable and installer, in dist\
.\build.ps1 -NoBundle  # executable only
.\build.ps1 -Dev       # development run
.\build.ps1 -Test      # Rust tests and interface texts
```

| Folder | Contents |
|---|---|
| `src-tauri/src/sources/` | One reader per source |
| `src-tauri/src/sync/` | What to download and when |
| `src-tauri/src/net.rs` | Daily budgets, gaps between requests, pauses |
| `src-tauri/src/model/` | Ratings, markets, season simulation, backtest |
| `src-tauri/src/leagues.rs` | Leagues and their rules |
| `ui/` | The interface, embedded in the executable as it is: no framework, no build step |

**Football model.** Attack and defence ratings (Dixon-Coles with time decay) from goals, xG and the goals implied
by past closing odds, corrected by an Elo rating and averaged with the current market when there is one. Every bet
on goals comes from the same score matrix, so the probabilities agree with each other. Corners and cards use a
negative binomial, scorers their xG per 90 minutes and the minutes they are expected to play.

**Basketball model.** Offensive and defensive ratings in points with a recent-form term, Elo with margin of
victory, back-to-backs and injuries, and a joint distribution of the two scores with overtime.

**Outrights.** Each simulated season draws the strength of the teams around their rating, then plays the matches
left. That uncertainty was tuned on 45 finished seasons of men's football: 81% of the final totals fell inside the
range the page gives as "8 times out of 10".

The executable also has modes without a window, useful on a separate archive:

```powershell
$env:GLASSBET_LEAGUES = "seriea,nba"                 # leagues to use
.\glassbet.exe --selftest <path>\test.db | Out-Host  # one download pass, then analysis, backtest and outrights
.\glassbet.exe --rank <path>\rank.db | Out-Host      # accuracy on past seasons, for every league
.\glassbet.exe --check <path>\rank.db | Out-Host     # outrights replayed on finished seasons
```

`GLASSBET_DATA` opens the app on another data folder, `GLASSBET_BUDGET` changes the daily requests per source
(`0` = no downloads).

## Disclaimer

GlassBet is an independent project. It is not affiliated with, endorsed by or connected to Eplay24, FotMob, ESPN,
DraftKings, the leagues or any other company or source named here; names and trademarks belong to their owners.
The data belongs to its sources and is subject to their terms: OpenLigaDB is published under the
[ODbL](https://opendatacommons.org/licenses/odbl/), Open-Meteo under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

The probabilities are statistical estimates for information only, not betting advice, and nothing guarantees they
are right. Gambling is for adults (18+, or the legal age where you live) and can be addictive: never bet money you
cannot afford to lose, and ask for help if it stops being a game.

## License

[MIT](LICENSE) © 2026 DebrisOfCode

Third-party material: the [Instrument Sans](https://github.com/Instrument/instrument-sans) font
([SIL Open Font License](ui/fonts/OFL.txt)) and icons from [Lucide](https://lucide.dev) (ISC License).
