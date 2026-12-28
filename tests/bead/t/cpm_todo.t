# bead: two dists that need different versions of one configure requirement
# (Module1 needs Builder 1, its dependency Module2 Builder 2) install into a lib that has
# Builder 1 already. cpm fails it: https://github.com/skaji/cpm/issues/269.
# From cpm's t/90_todo.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", 'CPAN::Test::Dummy::Perl5::cpm::Builder@1');
$app->run("lib", "install", "-L", "lib", 'CPAN::Test::Dummy::Perl5::cpm::Module1');
note $app->stderr;
# cpm fails here; bead installs it
is $app->exit_code, 0;
ok module_file($lib, "CPAN::Test::Dummy::Perl5::cpm::Module1");
ok module_file($lib, "CPAN::Test::Dummy::Perl5::cpm::Module2");
# Builder 2 builds Module2 from the artifact repository; the lib keeps its Builder 1
is installed_version($lib, "CPAN-Test-Dummy-Perl5-cpm-Builder"), "1";

done_testing;
