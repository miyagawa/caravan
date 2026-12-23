# copper: in a project, `copper install Foo` is `copper add Foo` (npm install foo); with
# -L DIR it also copies the project into DIR. Outside a project it needs -L DIR or -g.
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

$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $copper install 'Hash::MultiValue>=0.10'");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'Hash::MultiValue', '0\.10';$/m, "added from a subdirectory";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Hash-MultiValue-/m;

$app->cmd($copper, "install", "-L", "local", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'File::pushd';$/m;
ok $app->dir->child('local/lib/perl5/File/pushd.pm')->exists, "copied into local/";
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "the whole project";
like $app->stdout, qr/^Copied \d+ dists into /m;

$app->cmd($copper, "install", "--frozen", "Cookie::Baker");
isnt $app->exit_code, 0;
like $app->stderr, qr/--frozen can't add modules/;

$app->cmd($copper, "install", "-L", "x", "./Foo-1.0.tar.gz");
isnt $app->exit_code, 0;
like $app->stderr, qr/copper cpm install -L DIR/;
unlike $app->dir->child('cpanfile')->slurp, qr/Foo/;

done_testing;
