# bead: bead diff gets an archive the download cache doesn't have as installs do (PER-155):
# from the project mirror, then CPAN; with BEAD_MIRROR_ONLY, from the mirror alone, and
# it says why when the mirror lacks it
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);
use Path::Tiny ();

plan skip_all => "no git" unless `git --version` =~ /git/;

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
my @git = ("git", "-C", "$dir", "-c", "user.name=t", "-c", "user.email=t\@t");

$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->cmd_ok($bead, "install");
system(@git, "init", "-q") == 0 && system(@git, "add", "cpanfile", "cpanfile.snapshot") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->cmd_ok($bead, "install");

# a DarkPAN without Try-Tiny, and a download cache without its archives
my $dark = Path::Tiny->tempdir;
$dark->child('modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 0\n\n";
gzip \$text => $dark->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
$app->write_cpanfile("mirror 'file://$dark';\nrequires 'Try::Tiny', '== 0.31';\n");
my $forget = sub { $dir->child('.state/cache/dists')->remove_tree({ safe => 0 }) };

$forget->();
$app->cmd_ok($bead, "diff");
like $app->stdout, qr/^Try-Tiny 0\.30 -> 0\.31 \(Changes\):\n  0\.31 /m, "not on the mirror: from CPAN" or diag $app->stdout;

$forget->();
$app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, "diff");
like $app->stdout, qr{^Try-Tiny 0\.30 -> 0\.31: can't read the archives: E/ET/ETHER/Try-Tiny-0\.3[01]\.tar\.gz isn't on the project's mirror, and mirror-only is set: CPAN wasn't asked}m, "mirror-only: the mirror alone, and why" or diag $app->stdout;

done_testing;
