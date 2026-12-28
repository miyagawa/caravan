# caravan: the main CLI's commands work on a project (a cpanfile here or above, up to a git root).
# `caravan install` installs the project and takes no modules: `caravan add Foo` adds one, and
# `caravan lib install` (or `caravan cpanm` / `caravan cpm install`) installs modules without a project. --local copies the
# project into its local/, and -L DIR isn't taken (PER-207). Run from a subdirectory, the
# project's files stay at its root.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
# a git root bounds the search, so a cpanfile above the test dir isn't found
$app->cmd_ok("git", "init", "-q", ".");

# (caravan add here would start a project at this Git root: add_new_project.t)
for my $cmd (["install"], ["exec", "perl", "-e1"], ["package"]) {
    $app->run(@$cmd);
    is $app->exit_code, 2, "no project: caravan $cmd->[0] fails";
    like $app->stderr, qr/needs a project.*\n.*caravan init/s, "... and points to caravan init";
    if ($cmd->[0] eq "exec") {
        like $app->stderr, qr/^  caravan run COMMAND +run it without a project/m, "... and caravan exec to caravan run" or diag $app->stderr;
    } else {
        unlike $app->stderr, qr/caravan run/, "... and caravan $cmd->[0] not to caravan run";
    }
}
# caravan run doesn't need one: a script outside a project gets its own environment (PER-72)
$app->run("run", "-e", "print qq{core\n}");
is $app->stdout, "core\n", "no project: caravan run runs with core modules";
$app->run("run", "--refresh", "-e", "print qq{core\n}");
is $app->stdout, "core\n";
unlike $app->stderr, qr/Installed 0 dists|Up to date/, "... with no summary of an environment with no modules" or diag $app->stderr;
ok !$app->dir->child('cpanfile')->exists, "caravan run doesn't create a cpanfile";

$app->run("install", "-L", "extlib", "File::pushd");
isnt $app->exit_code, 0, "install with modules fails";
like $app->stderr, qr/caravan lib install -l extlib File::pushd/, "... and points to caravan lib install";

$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run("install", "Try::Tiny");
isnt $app->exit_code, 0, "in a project, install Foo fails";
like $app->stderr, qr/caravan add Try::Tiny/, "... and points to caravan add";

$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $caravan install -L lib");
is $app->exit_code, 2, "install -L DIR is refused";
like $app->stderr, qr/caravan install doesn't take -L lib: a project's modules are copied only into its local\/.*caravan install --local .*caravan lib install -L lib MODULE/s, "... and points to --local and caravan lib install";
ok !$app->dir->child('sub/lib')->exists, "... writing nothing";
ok !$app->dir->child('cpanfile.snapshot')->exists;
$app->cmd("sh", "-c", "cd sub && exec $caravan install --local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.caravan/env.json')->exists, "from a subdirectory, .caravan/ is at the root";
ok !$app->dir->child('sub/.caravan')->exists, "... not in the subdirectory";
ok $app->dir->child('cpanfile.snapshot')->exists, "the snapshot is the root's";
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "--local is the project's local/, from a subdirectory too";
ok !$app->dir->child('sub/local')->exists;

$app->cmd("sh", "-c", "cd sub && exec $caravan exec perl -MTry::Tiny -e 'print qq{ok}'");
is $app->stdout, "ok", "exec works from a subdirectory" or diag $app->stderr;
# perl -V there: the project's build is on @INC (from Carmel's t/subdir.t)
$app->run_in_dir('sub', "exec", "perl", "-V");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{^ +\S+/Try-Tiny-[\d.]+/blib/lib$}m, "exec perl -V from a subdirectory lists the project's build in \@INC" or diag $app->stdout;
# list, install --frozen (carton check) and install from a subdirectory too (from Carton's
# xt/cli/subdir.t)
$app->run_in_dir('sub', "list");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^Try::Tiny \([\d.]+\)$/m, "list works from a subdirectory";
my $sub_snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
$app->run_in_dir('sub', "install", "--frozen");
is $app->exit_code, 0, "install --frozen from a subdirectory: the snapshot satisfies the cpanfile" or diag $app->stderr;
$app->run_in_dir('sub', "install");
is $app->exit_code, 0, "install from a subdirectory" or diag $app->stderr;
like $app->stderr, qr/^Up to date \(\d+ dists?\)$/m, "... has the root's project up to date" or diag $app->stderr;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $sub_snap, "... and leaves its snapshot alone";
ok !$app->dir->child('sub/cpanfile.snapshot')->exists && !$app->dir->child('sub/.caravan')->exists, "... writing nothing in the subdirectory";

$app->dir->child('local')->remove_tree({ safe => 0 });
$app->run("install", "--local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "--local copies the project";
like $app->stderr, qr/^Copied \d+ dists? into /m;
like $app->stderr, qr/^(Installed|Up to date)[^\n]*\n(?: [-+~][^\n]*\n)*Copied /m, "the copy is said after the summary" or diag $app->stderr;
$app->run_ok("install");
like $app->stderr, qr/\AUp to date \(\d+ dists?\)\n\z/, "a no-op install says it's up to date, and no more" or diag $app->stderr;
$app->run_ok("update");
like $app->stderr, qr/\AUp to date \(\d+ dists?\)\n\z/, "... so does a no-op update" or diag $app->stderr;

$app->run("cpm", "install", "-L", "extlib", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('extlib/lib/perl5/File/pushd.pm')->exists, "caravan cpm install -L DIR Foo installs Foo into DIR";
unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/File-pushd/, "... without changing the snapshot";

$app->run("add", "Cookie::Baker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->dir->child('cpanfile')->slurp, qr/^requires 'Cookie::Baker';$/m, "caravan add adds";

done_testing;
