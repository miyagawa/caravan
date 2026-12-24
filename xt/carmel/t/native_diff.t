# bead: bead diff, the snapshot's changes since git's HEAD with changelog entries (PER-76)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "no git" unless `git --version` =~ /git/;

my $bead = Bead::XT::bead_bin();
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

# two snapshot files
my $old = $dir->child('old.snapshot');
$old->spew(scalar `git -C $dir show HEAD:cpanfile.snapshot`);
$app->cmd_ok($bead, "diff", "--no-changes", "$old", $dir->child('cpanfile.snapshot')->stringify);
like $app->stdout, qr/^M Try-Tiny \(0\.30 -> 0\.32\)$/m;

done_testing;
