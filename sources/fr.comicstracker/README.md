# Comics Tracker

Aidoku source for `https://comics-tracker.net`.

Supports the A-Z series list, recent albums, search, series/album details and
the online reader. Only French (VF) albums are listed.

Each series is a manga and each French album is a chapter. Albums also show up
on their own in search and recent results, as a manga with a single chapter.

## Build

```sh
aidoku package
```

From the repository root, the full verification/build flow is:

```sh
scripts/verify-comicstracker.sh
```

## Test

The live tests need network access and Aidoku's test runner:

```sh
cargo install --git https://github.com/Aidoku/aidoku-rs aidoku-test-runner
cargo test
```
