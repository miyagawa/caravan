# copper: `copper install Foo` never changes a cpanfile (uv's shape; `copper add Foo` does).
# Module targets need -L DIR or -g, in a project or not; in a project, plain
# `copper install Foo` points to `copper add`. Without modules, -L DIR copies the project.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $copper = Copper::XT::copper_bin();
my $app = cli();

$app->cmd($copper, "install", "Try::Tiny");
isnt $app->exit_code, 0, "no project: needs -L or -g";
like $app->stderr, qr/Outside a project/;

$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($copper, "install");
is $app->exit_code, 0 or diag $app->stderr;
my $cpanfile = $app->dir->child('cpanfile')->slurp;

$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $copper install 'Hash::MultiValue>=0.10'");
isnt $app->exit_code, 0, "in a project, install Foo doesn't add it";
like $app->stderr, qr/copper add Hash::MultiValue>=0\.10/, "it points to copper add";
is $app->dir->child('cpanfile')->slurp, $cpanfile, "the cpanfile is unchanged";

$app->cmd($copper, "install", "-L", "extlib", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('extlib/lib/perl5/File/pushd.pm')->exists, "-L DIR Foo installs Foo into DIR";
ok !$app->dir->child('extlib/lib/perl5/Try/Tiny.pm')->exists, "... and not the project";
is $app->dir->child('cpanfile')->slurp, $cpanfile, "... without changing the cpanfile";
unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/File-pushd/, "... or the snapshot";

$app->cmd($copper, "install", "-L", "local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "-L DIR alone copies the project";
like $app->stdout, qr/^Copied \d+ dists? into /m;

$app->cmd($copper, "add", "Cookie::Baker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'Cookie::Baker';$/m, "copper add adds";

done_testing;
