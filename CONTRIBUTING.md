# Contributing

Issues and pull requests are welcome [here](https://github.com/Baph0Mau5/sigil-hvnt3r).

- **Bugs:** say which device, which Sigil-Hvnt3r version (the web page shows it) and what you did.
  The log is at `/data/rayhunter/rayhunter.log`. Look it over before you paste it: it can hold
  locations and cell details.
- **Pull requests:** keep them to one change each. CI runs `cargo fmt --check`, `cargo clippy`, the
  tests and the web checks (`npm run lint`, `check` and `test` in `daemon/web`), so run those first.
- **Rayhunter bugs** (the ones in EFF's version too) are better fixed there:
  https://github.com/EFForg/rayhunter.
- **Think it found a real IMSI catcher?** The EFF wants to hear about it, privately. Their FAQ says how:
  https://efforg.github.io/rayhunter/faq.html
