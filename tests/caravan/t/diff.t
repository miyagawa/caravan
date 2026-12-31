# caravan: caravan diff, the snapshot's changes since git's HEAD with changelog entries (PER-76)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use File::Temp ();
use Path::Tiny ();

plan skip_all => "no git" unless `git --version` =~ /git/;

my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
my $dir = $app->dir;
my @git = ("git", "-C", "$dir", "-c", "user.name=t", "-c", "user.email=t\@t");

$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->run_ok("install");
system(@git, "init", "-q") == 0 && system(@git, "add", "cpanfile", "cpanfile.snapshot") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;

$app->run_ok("diff");
like $app->stdout, qr/^No changes to the snapshot since HEAD$/m;

$app->write_cpanfile("requires 'Try::Tiny', '== 0.32';\nrequires 'Test::Fatal';\n");
$app->run_ok("install");

$app->run_ok("diff");
my $out = $app->stdout;
like $out, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m, "upgraded";
like $out, qr/^A Test-Fatal \(/m, "added";
like $out, qr/^Try-Tiny 0\.30 -> 0\.32 \(Changes\):\n  0\.32 /m, "the changelog from 0.32";
like $out, qr/^  0\.31 /m, "and 0.31";
unlike $out, qr/^  0\.30 /m, "not 0.30, which was there before";

$app->run_ok("diff", "--no-changes");
unlike $app->stdout, qr/Changes\):/, "--no-changes: the list only";

# --code: the upgraded dists' code diff (Carmel #86)
$app->run_ok("diff", "--code");
like $app->stdout, qr{^--- Try-Tiny-0\.30/lib/Try/Tiny\.pm\n\+\+\+ Try-Tiny-0\.32/lib/Try/Tiny\.pm$}m, "--code";
unlike $app->stdout, qr/Test-Fatal/, "added dists have nothing to compare";
$app->run_ok("diff", "--code=Try::Tiny");
like $app->stdout, qr{^\+\+\+ Try-Tiny-0\.32/}m, "--code=MODULE";
$app->run("diff", "--code=Test::Fatal");
isnt $app->exit_code, 0;
like $app->stderr, qr/no upgraded dist providing Test::Fatal/;

# two snapshot files
my $old = $dir->child('old.snapshot');
$old->spew(scalar `git -C $dir show HEAD:cpanfile.snapshot`);
$app->run_ok("diff", "--no-changes", "$old", $dir->child('cpanfile.snapshot')->stringify);
like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;

# two snapshot files, named from a subdirectory: read from there
$dir->child('sub')->mkpath;
$dir->child('sub/old.snapshot')->spew(scalar `git -C $dir show HEAD:cpanfile.snapshot`);
$app->run_in_dir('sub', "diff", "--no-changes", "old.snapshot", "../cpanfile.snapshot");
is $app->exit_code, 0, "caravan diff OLD NEW from a subdirectory" or diag $app->stderr;
like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;

# a downgrade: the entries it drops, (0.30, 0.32], not the ones older than both (PER-76)
$app->run_ok("diff", $dir->child('cpanfile.snapshot')->stringify, "$old");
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
    $app->cmd("sh", "-c", "cd '$elsewhere' && exec '$caravan' diff --no-changes old.snapshot new.snapshot");
    is $app->exit_code, 0, "caravan diff OLD NEW outside a project" or diag $app->stderr;
    like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;
    $app->cmd("sh", "-c", "cd '$elsewhere' && exec '$caravan' diff");
    isnt $app->exit_code, 0, "caravan diff against HEAD still needs one";
    like $app->stderr, qr/needs a project/;
}

# a release by another PAUSE ID than the old one: the line names both uploaders
{
    my $tmp = File::Temp::tempdir(CLEANUP => 1);
    my $snap = sub {
        my ($file, @dists) = @_;
        my $text = "# carton snapshot format: version 1.0\nDISTRIBUTIONS\n";
        for (@dists) {
            my ($name, $path, $pkg, $v) = @$_;
            $text .= "  $name\n    pathname: $path\n    provides:\n      $pkg $v\n    requirements:\n      ExtUtils::MakeMaker 0\n";
        }
        Path::Tiny::path("$tmp/$file")->spew($text);
        "$tmp/$file";
    };
    my $o = $snap->("old.snapshot",
        ["Net-Server-2.014", "R/RH/RHANDOM/Net-Server-2.014.tar.gz", "Net::Server", "2.014"],
        ["Try-Tiny-0.30", "E/ET/ETHER/Try-Tiny-0.30.tar.gz", "Try::Tiny", "0.30"]);
    my $n = $snap->("new.snapshot",
        ["Net-Server-2.015", "B/BB/BBB/Net-Server-2.015.tar.gz", "Net::Server", "2.015"],
        ["Try-Tiny-0.32", "E/ET/ETHER/Try-Tiny-0.32.tar.gz", "Try::Tiny", "0.32"]);
    $app->run_ok("diff", "--no-changes", $o, $n);
    like $app->stdout, qr/^M Net-Server \(2\.014 -> 2\.015, uploader RHANDOM -> BBB\)$/m, "a new uploader";
    like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m, "the same uploader: nothing more";
}

# from Carmel's t/diff.t: no Git yet, then what `caravan update` changed, from the root and from
# a subdirectory
{
    my $ct = cli();
    my $cdir = $ct->dir;
    my @cgit = ("git", "-C", "$cdir", "-c", "user.name=t", "-c", "user.email=t\@t");
    $ct->write_cpanfile("requires 'Class::Tiny', '== 1.006';\n");
    $ct->run_ok("install");
    $ct->run("diff");
    isnt $ct->exit_code, 0, "caravan diff with no Git repository fails";
    like $ct->stderr, qr/^error: can't read \S*cpanfile\.snapshot at HEAD: not in a git repository, or not committed there$/m, "... saying it can't read the snapshot at HEAD" or diag $ct->stderr;

    system(@cgit, "init", "-q") == 0 && system(@cgit, "add", ".") == 0 && system(@cgit, "commit", "-qm", "initial") == 0 or die;
    $ct->write_cpanfile("requires 'Class::Tiny';\n");
    $ct->run_ok("update");
    like $ct->dir->child('cpanfile.snapshot')->slurp, qr/^  Class-Tiny-(?!1\.006\n)[\d.]+$/m, "caravan update moved Class::Tiny on";
    $ct->run_ok("diff");
    like $ct->stdout, qr/^M Class-Tiny \(1\.006 -> [\d.]+\)$/m, "caravan diff shows the update";

    $cdir->child('t')->mkpath;
    $ct->run_in_dir('t', "diff");
    is $ct->exit_code, 0, "caravan diff from a subdirectory" or diag $ct->stderr;
    like $ct->stdout, qr/^M Class-Tiny \(1\.006 -> [\d.]+\)$/m, "... compares the root's snapshot with HEAD";
}

done_testing;
