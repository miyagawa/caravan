# bead: bead diff, the snapshot's changes since git's HEAD with changelog entries (PER-76)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use File::Temp ();
use Path::Tiny ();

plan skip_all => "no git" unless `git --version` =~ /git/;

my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;
my @git = ("git", "-C", "$dir", "-c", "user.name=t", "-c", "user.email=t\@t");

$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->cmd_ok($bead, "install");
system(@git, "init", "-q") == 0 && system(@git, "add", "cpanfile", "cpanfile.snapshot") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;

$app->cmd_ok($bead, "diff");
like $app->stdout, qr/^No changes to the snapshot since HEAD$/m;

$app->write_cpanfile("requires 'Try::Tiny', '== 0.32';\nrequires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");

$app->cmd_ok($bead, "diff");
my $out = $app->stdout;
like $out, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m, "upgraded";
like $out, qr/^A Test-Fatal \(/m, "added";
like $out, qr/^Try-Tiny 0\.30 -> 0\.32 \(Changes\):\n  0\.32 /m, "the changelog from 0.32";
like $out, qr/^  0\.31 /m, "and 0.31";
unlike $out, qr/^  0\.30 /m, "not 0.30, which was there before";

$app->cmd_ok($bead, "diff", "--no-changes");
unlike $app->stdout, qr/Changes\):/, "--no-changes: the list only";

# --code: the upgraded dists' code diff (Carmel #86)
$app->cmd_ok($bead, "diff", "--code");
like $app->stdout, qr{^--- Try-Tiny-0\.30/lib/Try/Tiny\.pm\n\+\+\+ Try-Tiny-0\.32/lib/Try/Tiny\.pm$}m, "--code";
unlike $app->stdout, qr/Test-Fatal/, "added dists have nothing to compare";
$app->cmd_ok($bead, "diff", "--code=Try::Tiny");
like $app->stdout, qr{^\+\+\+ Try-Tiny-0\.32/}m, "--code=MODULE";
$app->cmd($bead, "diff", "--code=Test::Fatal");
isnt $app->exit_code, 0;
like $app->stderr, qr/No upgraded dist providing Test::Fatal/;

# two snapshot files
my $old = $dir->child('old.snapshot');
$old->spew(scalar `git -C $dir show HEAD:cpanfile.snapshot`);
$app->cmd_ok($bead, "diff", "--no-changes", "$old", $dir->child('cpanfile.snapshot')->stringify);
like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;

# two snapshot files, named from a subdirectory: read from there
$dir->child('sub')->mkpath;
$dir->child('sub/old.snapshot')->spew(scalar `git -C $dir show HEAD:cpanfile.snapshot`);
$app->cmd_in_dir('sub', $bead, "diff", "--no-changes", "old.snapshot", "../cpanfile.snapshot");
is $app->exit_code, 0, "bead diff OLD NEW from a subdirectory" or diag $app->stderr;
like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;

# a downgrade: the entries it drops, (0.30, 0.32], not the ones older than both (PER-76)
$app->cmd_ok($bead, "diff", $dir->child('cpanfile.snapshot')->stringify, "$old");
$out = $app->stdout;
like $out, qr/^M Try-Tiny \(0\.32 -> 0\.30\)$/m, "downgraded";
like $out, qr/^Try-Tiny 0\.32 -> 0\.30, dropping \(Changes\):\n  0\.32 /m, "the entries dropped, from 0.32";
like $out, qr/^  0\.31 /m, "and 0.31";
unlike $out, qr/^  0\.(30|29|28) /m, "not the entries older than both";

# two snapshot files need no project
{
    my $elsewhere = File::Temp::tempdir(CLEANUP => 1);
    my $new = "$elsewhere/new.snapshot";
    Path::Tiny::path($new)->spew($dir->child('cpanfile.snapshot')->slurp);
    Path::Tiny::path("$elsewhere/old.snapshot")->spew($old->slurp);
    $app->cmd("sh", "-c", "cd '$elsewhere' && exec '$bead' diff --no-changes old.snapshot new.snapshot");
    is $app->exit_code, 0, "bead diff OLD NEW outside a project" or diag $app->stderr;
    like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;
    $app->cmd("sh", "-c", "cd '$elsewhere' && exec '$bead' diff");
    isnt $app->exit_code, 0, "bead diff against HEAD still needs one";
    like $app->stderr, qr/needs a project/;
}

done_testing;
