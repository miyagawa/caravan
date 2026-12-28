# caravan: a new project from nothing. An empty CARAVAN_HOME and cache, no perl of caravan's
# own: `caravan init --perl` downloads a relocatable perl and pins it, `caravan add` builds
# with it and writes the snapshot, `caravan exec` runs that perl with the closure on @INC.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "relocatable-perl has macOS/Linux builds only" unless $^O eq 'darwin' || $^O eq 'linux';

my $app = cli(clean => 1);

$app->run_ok("init", "--perl", "5.44");
like $app->stderr, qr/Pinned perl 5\.44/;
# the full version, as plenv names versions (plenv can't find "5.44")
like $app->dir->child('.perl-version')->slurp, qr/\A5\.44\.\d+\n\z/;
ok -e $app->dir->child('cpanfile');

$app->run("init");
isnt $app->exit_code, 0, "init refuses an existing cpanfile";

$app->run_ok("add", "Hash::MultiValue");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;
my $home = $app->dir->child('.state/caravan-home')->realpath;
ok glob("$home/builds/5.44.*/*/Hash-MultiValue-*"), "built with the downloaded perl";

$app->run_ok("exec", "perl", "-MHash::MultiValue", "-e", 'printf "%vd %s", $^V, $^X');
like $app->stdout, qr/^5\.44\.\d+ \Q$home\E\/perls\//, "exec runs the pinned perl" or diag $app->stdout;

$app->run("exec", "perl", "-MTry::Tiny", "-e1");
isnt $app->exit_code, 0, "modules outside the cpanfile aren't on \@INC";

done_testing;
