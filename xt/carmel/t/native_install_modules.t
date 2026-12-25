# bead: native commands work on a project (a cpanfile here or above, up to a git root).
# `bead install` installs the project and takes no modules: `bead add Foo` adds one, and
# `bead cpanm` / `bead cpm install` install modules without a project. -L DIR copies the
# project into DIR. Run from a subdirectory, the project's files stay at its root.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
# a git root bounds the search, so a cpanfile above the test dir isn't found
$app->cmd_ok("git", "init", "-q", ".");

# (bead add here would start a project at this Git root: native_add_new_project.t)
for my $cmd (["install"], ["exec", "perl", "-e1"], ["package"]) {
    $app->cmd($bead, @$cmd);
    isnt $app->exit_code, 0, "no project: bead $cmd->[0] fails";
    like $app->stderr, qr/needs a project.*\n.*bead init/s, "... and points to bead init";
}
# bead run doesn't need one: a script outside a project gets its own environment (PER-72)
$app->cmd($bead, "run", "-e", "print qq{core\n}");
is $app->stdout, "core\n", "no project: bead run runs with core modules";
ok !$app->dir->child('cpanfile')->exists, "bead run doesn't create a cpanfile";

$app->cmd($bead, "install", "-L", "extlib", "File::pushd");
isnt $app->exit_code, 0, "install with modules fails";
like $app->stderr, qr/bead cpanm -nL extlib File::pushd/, "... and points to bead cpanm";
like $app->stderr, qr/bead cpm install -L extlib File::pushd/, "... and bead cpm";

$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install", "Try::Tiny");
isnt $app->exit_code, 0, "in a project, install Foo fails";
like $app->stderr, qr/bead add Try::Tiny/, "... and points to bead add";

$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $bead install -L lib");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.bead/env.json')->exists, "from a subdirectory, .bead/ is at the root";
ok !$app->dir->child('sub/.bead')->exists, "... not in the subdirectory";
ok $app->dir->child('cpanfile.snapshot')->exists, "the snapshot is the root's";
ok $app->dir->child('sub/lib/lib/perl5/Try/Tiny.pm')->exists, "-L DIR is relative to where bead ran";

$app->cmd("sh", "-c", "cd sub && exec $bead exec perl -MTry::Tiny -e 'print qq{ok}'");
is $app->stdout, "ok", "exec works from a subdirectory" or diag $app->stderr;

$app->cmd($bead, "install", "-L", "local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "-L DIR copies the project";
like $app->stdout, qr/^Copied \d+ dists? into /m;

$app->cmd($bead, "cpm", "install", "-L", "extlib", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('extlib/lib/perl5/File/pushd.pm')->exists, "bead cpm install -L DIR Foo installs Foo into DIR";
unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/File-pushd/, "... without changing the snapshot";

$app->cmd($bead, "add", "Cookie::Baker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'Cookie::Baker';$/m, "bead add adds";

done_testing;
