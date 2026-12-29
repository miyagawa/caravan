# site

The website at https://caravan.cpanmin.us: plain HTML, CSS and JS. The Site workflow (`.github/workflows/site.yml`) publishes it to GitHub Pages on each push to master that changes the site, the README or the source, and when a release is published. `dist/install.sh` is served as `/install.sh`.

## Pages

- `index.html` (`/`) and `start.html` (`/start`) are written by hand.
- `build.py` generates the rest from `_layout.html`:
  - `/commands/`: the command reference, from `caravan generate json`. That's the man pages' content: each command's help, the aliases' help, and `caravan-env(7)` and `caravan-toml(5)`. When a command is added, give it a group in `build.py`'s `GROUPS`, or the build fails.
  - `/guides`, `/compatibility` and `/faq`: the README's "Everyday tasks" and "Advanced topics", its aliases section and its FAQ. Links between README sections are pointed at the page that holds them.
  - `/dev/`: the same pages for the master branch. The pages at the root follow the latest release: its README, and its `caravan generate json` (releases before 1.0.2 don't have it, so the root takes master's reference until then).

  `build.py --check DIR` fails on any internal link or anchor that doesn't resolve.

## Preview

Build into a scratch directory, then serve it:

```sh
cargo build --release
out=$(mktemp -d)
cp -R site/. "$out"
rm "$out/README.md" "$out/_layout.html" "$out/build.py"
target/release/caravan generate json > "$out/ref.json"
uv run --with markdown-it-py python3 site/build.py --reference "$out/ref.json" --readme README.md --out "$out"
python3 site/build.py --check "$out"
python3 -m http.server -d "$out"
```

Links use GitHub Pages' addresses, with no `.html` (`/start`, `/commands/install`). Python's server doesn't add `.html`, so open pages by their file name (`/start.html`).

## Analytics

The pages load Umami analytics from s.miyagawa.co, under miyagawa.co's website ID: filter the Umami dashboard by hostname to see this site. `data-domains` keeps local previews out of the counts.
