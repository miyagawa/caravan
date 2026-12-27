# bead: the main CLI's commands work on a project (a cpanfile here or above, up to a git root).
# `bead install` installs the project and takes no modules: `bead add Foo` adds one, and
# `bead lib install` (or `bead cpanm` / `bead cpm install`) installs modules without a project. --local copies the
# project into its local/, and -L DIR isn't taken (PER-207). Run from a subdirectory, the
# project's files stay at its root.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
# a git root bounds the search, so a cpanfile above the test dir isn't found
$app->cmd_ok("git", "init", "-q", ".");

# (bead add here would start a project at this Git root: add_new_project.t)
for my $cmd (["install"], ["exec", "perl", "-e1"], ["package"]) {
    $app->cmd($bead, @$cmd);
    isnt $app->exit_code, 0, "no project: bead $cmd->[0] fails";
    like $app->stderr, qr/needs a project.*\n.*bead init/s, "... and points to bead init";
    if ($cmd->[0] eq "exec") {
        like $app->stderr, qr/^  bead run COMMAND +run it without a project/m, "... and bead exec to bead run" or diag $app->stderr;
    } else {
        unlike $app->stderr, qr/bead run/, "... and bead $cmd->[0] not to bead run";
    }
}
# bead run doesn't need one: a script outside a project gets its own environment (PER-72)
$app->cmd($bead, "run", "-e", "print qq{core\n}");
is $app->stdout, "core\n", "no project: bead run runs with core modules";
$app->cmd($bead, "run", "--refresh", "-e", "print qq{core\n}");
is $app->stdout, "core\n";
unlike $app->stderr, qr/Installed 0 dists|Up to date/, "... with no summary of an environment with no modules" or diag $app->stderr;
ok !$app->dir->child('cpanfile')->exists, "bead run doesn't create a cpanfile";

$app->cmd($bead, "install", "-L", "extlib", "File::pushd");
isnt $app->exit_code, 0, "install with modules fails";
like $app->stderr, qr/bead lib install -l extlib File::pushd/, "... and points to bead lib install";

$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install", "Try::Tiny");
isnt $app->exit_code, 0, "in a project, install Foo fails";
like $app->stderr, qr/bead add Try::Tiny/, "... and points to bead add";

$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $bead install -L lib");
is $app->exit_code, 2, "install -L DIR is refused";
like $app->stderr, qr/bead install doesn't take -L lib: a project's modules are copied only into its local\/.*bead install --local .*bead lib install -L lib MODULE/s, "... and points to --local and bead lib install";
ok !$app->dir->child('sub/lib')->exists, "... writing nothing";
ok !$app->dir->child('cpanfile.snapshot')->exists;
$app->cmd("sh", "-c", "cd sub && exec $bead install --local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.bead/env.json')->exists, "from a subdirectory, .bead/ is at the root";
ok !$app->dir->child('sub/.bead')->exists, "... not in the subdirectory";
ok $app->dir->child('cpanfile.snapshot')->exists, "the snapshot is the root's";
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "--local is the project's local/, from a subdirectory too";
ok !$app->dir->child('sub/local')->exists;

$app->cmd("sh", "-c", "cd sub && exec $bead exec perl -MTry::Tiny -e 'print qq{ok}'");
is $app->stdout, "ok", "exec works from a subdirectory" or diag $app->stderr;

$app->dir->child('local')->remove_tree({ safe => 0 });
$app->cmd($bead, "install", "--local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "--local copies the project";
like $app->stderr, qr/^Copied \d+ dists? into /m;
like $app->stderr, qr/^(Installed|Up to date)[^\n]*\n(?: [-+~][^\n]*\n)*Copied /m, "the copy is said after the summary" or diag $app->stderr;
$app->cmd_ok($bead, "install");
like $app->stderr, qr/\AUp to date \(\d+ dists?\)\n\z/, "a no-op install says it's up to date, and no more" or diag $app->stderr;
$app->cmd_ok($bead, "update");
like $app->stderr, qr/\AUp to date \(\d+ dists?\)\n\z/, "... so does a no-op update" or diag $app->stderr;

$app->cmd($bead, "cpm", "install", "-L", "extlib", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('extlib/lib/perl5/File/pushd.pm')->exists, "bead cpm install -L DIR Foo installs Foo into DIR";
unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/File-pushd/, "... without changing the snapshot";

$app->cmd($bead, "add", "Cookie::Baker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'Cookie::Baker';$/m, "bead add adds";

done_testing;
