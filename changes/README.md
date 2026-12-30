# Unreleased changes

Each change that users will notice gets its own file here, instead of an edit to `CHANGELOG.md`. Pull requests then don't conflict over the top of the changelog. When Caravan is released, the entries move into `CHANGELOG.md` and the files are deleted.

## Naming the file

Name the file by the change's GitHub issue number, such as `changes/13.md`. If more than one pull request may fix the issue, add a short slug after the number, such as `changes/12-per-os.md` and `changes/12-audit.md`. Then two pull requests don't both add the same file, which git can't merge. If the change has no issue, use a slug alone, such as `changes/help-env.md`. A slug is lowercase letters, digits and `-`.

Don't name the file after its pull request: the number isn't known until the pull request is open. The issue and pull request numbers go in the entry itself (below).

If one pull request's entry already covers the change, edit that file once it's on master instead of adding another.

## Writing the entry

The file holds the entry exactly as it should appear in `CHANGELOG.md`: one top-level `- ` bullet, with sub-bullets indented by two spaces if it needs them.

- Start with the kind of change: "Added ...", "Improved ...", "Fixed a bug where ...", or "Changed ...". For a fix, say what went wrong, then what Caravan does now.
- Say what the reader gets, in short sentences. Leave out how it works inside.
- End the first line with the issue and pull request numbers, issue first: "(#10, #11)". If a change has none, leave them out.

An example, `changes/7.md`:

```markdown
- Improved build speed for distributions with a `Makefile.PL`. Caravan now tells ExtUtils::MakeMaker which perl is running it, so MakeMaker doesn't start that perl again to check it (#7).
  - To turn it off, set `CARAVAN_DISABLE=mm-perl`.
```

CI checks that each file starts with a `- ` bullet.

## At release time

The person or agent making the release moves the entries into `CHANGELOG.md`:

1. Read every file in `changes/` except this README.
2. In `CHANGELOG.md`, add the section `## VERSION - DATE`, such as `## 1.0.4 - 2027-01-05`, below `## Unreleased` and its one-line note, and above the previous release.
3. Put the entries in it, one after another with no blank lines between them. List Added entries first, then Improved, Fixed and Changed, and then any other. Within each kind, list numbered files in numeric order, then slugs in alphabetical order.
4. Read the section as a whole. If two entries describe the same change, merge them. Reword an entry only if it doesn't follow the rules above. Keep its issue and pull request numbers.
5. Delete the files you moved, and leave this README.

Then `dist/release-notes VERSION` prints the section, as the Release workflow does.
