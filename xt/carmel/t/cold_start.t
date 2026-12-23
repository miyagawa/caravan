# bead: a new project from nothing. An empty BEAD_HOME and cache, no perl of bead's
# own: `bead init --perl` downloads a relocatable perl and pins it, `bead add` builds
# with it and writes the snapshot, `bead exec` runs that perl with the closure on @INC.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "relocatable-perl has macOS/Linux builds only" unless $^O eq 'darwin' || $^O eq 'linux';

my $bead = Bead::XT::bead_bin();
my $app = cli(clean => 1);

$app->cmd_ok($bead, "init", "--perl", "5.44");
like $app->stdout, qr/Pinned perl 5\.44/;
# the full version, as plenv names versions (plenv can't find "5.44")
like $app->dir->child('.perl-version')->slurp, qr/\A5\.44\.\d+\n\z/;
ok -e $app->dir->child('cpanfile');

$app->cmd($bead, "init");
isnt $app->exit_code, 0, "init refuses an existing cpanfile";

$app->cmd_ok($bead, "add", "Hash::MultiValue");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;
my $home = $app->dir->child('.state/bead-home')->realpath;
ok glob("$home/builds/5.44.*/*/Hash-MultiValue-*"), "built with the downloaded perl";

$app->cmd_ok($bead, "exec", "perl", "-MHash::MultiValue", "-e", 'printf "%vd %s", $^V, $^X');
like $app->stdout, qr/^5\.44\.\d+ \Q$home\E\/perls\//, "exec runs the pinned perl" or diag $app->stdout;

$app->cmd($bead, "exec", "perl", "-MTry::Tiny", "-e1");
isnt $app->exit_code, 0, "modules outside the cpanfile aren't on \@INC";

done_testing;
