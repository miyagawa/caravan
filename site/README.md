# site

The website at https://caravan.cpanmin.us: plain HTML, CSS and JS with no build step. The Site workflow (`.github/workflows/site.yml`) publishes this directory to GitHub Pages on each push to master that changes it, with `dist/install.sh` served as `/install.sh`.

Open `index.html` in a browser to preview it. Both pages load Umami analytics from s.miyagawa.co, under miyagawa.co's website ID: filter the Umami dashboard by hostname to see this site. `data-domains` keeps local previews out of the counts.
