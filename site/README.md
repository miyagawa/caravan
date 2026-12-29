# site

The website at https://caravan.cpanmin.us: plain HTML, CSS and JS with no build step. The Site workflow (`.github/workflows/site.yml`) publishes this directory to GitHub Pages on each push to master that changes it, with `dist/install.sh` served as `/install.sh`.

Links use GitHub Pages' addresses: `/` for the home page and `/start` for `start.html`, with no `.html`. To preview, run `python3 -m http.server -d site` and open http://localhost:8000. That server doesn't add `.html`, so open the other pages by their file name (`/start.html`). Both pages load Umami analytics from s.miyagawa.co, under miyagawa.co's website ID: filter the Umami dashboard by hostname to see this site. `data-domains` keeps local previews out of the counts.
