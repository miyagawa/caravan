# Third-party code

Caravan is licensed under the MIT License or the Apache License, Version 2.0, at your option (see LICENSE-MIT and LICENSE-APACHE). The parts below come from other projects and keep their authors' terms.

## Parse::PMFile

`src/runtime/Parse/PMFile.pm` is [Parse::PMFile](https://metacpan.org/pod/Parse::PMFile) 0.47. Caravan embeds it in the `caravan` binary and runs it to read a distribution's packages and versions the way PAUSE does.

Copyright 1995 - 2013 by Andreas Koenig for most of the code.
Copyright 2013 by Kenichi Ishigaki for some.

This program is free software; you can redistribute it and/or modify it under the same terms as Perl itself (the Artistic License or the GNU General Public License, version 1 or later).

## Test suites

The test suites in `tests/cpanm/`, `tests/carton/`, `tests/carmel/` and `tests/cpm/` are adapted from the test suites of App::cpanminus, Carton, Carmel and App::cpm. Like those distributions, they're free software: you can redistribute and modify them under the same terms as Perl itself (the Artistic License or the GNU General Public License, version 1 or later). They're in the repository only, not in the `caravan` binary or the crate.

The distributions under `tests/cpanm/testdist/` and other fixture directories are test data from CPAN, each under its own authors' terms.
