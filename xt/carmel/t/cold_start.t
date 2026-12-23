# copper: a new project from nothing. An empty COPPER_HOME and cache, no perl of copper's
# own: `copper init --perl` downloads a relocatable perl and pins it, `copper add` builds
# with it and writes the snapshot, `copper exec` runs that perl with the closure on @INC.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();
plan skip_all => "relocatable-perl has macOS/Linux builds only" unless $^O eq 'darwin' || $^O eq 'linux';

my $copper = Copper::XT::copper_bin();
my $app = cli(clean => 1);

$app->cmd_ok($copper, "init", "--perl", "5.44");
like $app->stdout, qr/Pinned perl 5\.44/;
is $app->dir->child('.perl-version')->slurp, "5.44\n";
ok -e $app->dir->child('cpanfile');

$app->cmd($copper, "init");
isnt $app->exit_code, 0, "init refuses an existing cpanfile";

$app->cmd_ok($copper, "add", "Hash::MultiValue");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;
my $home = $app->dir->child('.state/copper-home')->realpath;
ok glob("$home/builds/5.44.*/*/Hash-MultiValue-*"), "built with the downloaded perl";

$app->cmd_ok($copper, "exec", "perl", "-MHash::MultiValue", "-e", 'printf "%vd %s", $^V, $^X');
like $app->stdout, qr/^5\.44\.\d+ \Q$home\E\/perls\//, "exec runs the pinned perl" or diag $app->stdout;

$app->cmd($copper, "exec", "perl", "-MTry::Tiny", "-e1");
isnt $app->exit_code, 0, "modules outside the cpanfile aren't on \@INC";

done_testing;
