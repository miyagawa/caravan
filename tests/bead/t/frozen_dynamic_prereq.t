# bead: --frozen (bead carton --deployment) and a dist that asks, when it's configured, for a
# module the snapshot doesn't pin: the error says that's why (Carton #252)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

# Bead::Test::Dyn needs Test::Fatal only when NEEDX is set
my $root = $dir->child('build/Bead-Test-Dyn-1');
$root->child('lib/Bead/Test')->mkpath;
$root->child('lib/Bead/Test/Dyn.pm')->spew(qq{package Bead::Test::Dyn;\nour \$VERSION = "1";\n1;\n});
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Bead::Test::Dyn", VERSION_FROM => "lib/Bead/Test/Dyn.pm", PREREQ_PM => { $ENV{NEEDX} ? ("Test::Fatal" => 0) : () });
PL
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-Dyn-1.tar.gz'), "Bead-Test-Dyn-1") == 0 or die;
$app->write_cpanfile("requires 'Bead::Test::Dyn', url => 'file:Bead-Test-Dyn-1.tar.gz';\n");
$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
unlike $dir->child('cpanfile.snapshot')->slurp, qr/Test::Fatal/, "the snapshot has no Test::Fatal";

# built again, elsewhere, with NEEDX set
my $n = 0;
my $fresh = sub { "BEAD_HOME=" . $dir->child(".state/home-" . ++$n) };

$app->cmd("env", $fresh->(), "NEEDX=1", $bead, "install", "--frozen");
isnt $app->exit_code, 0, "install --frozen fails";
like $app->stderr, qr/^error: Test::Fatal \(required by Bead-Test-Dyn-1\) isn't in cpanfile\.snapshot, so it can't be installed with --frozen: Bead-Test-Dyn-1 asks for it when it's configured here, and didn't where the snapshot was made\. Run `bead install` without --frozen to add it, and commit the snapshot\.$/m, "... and says why" or diag $app->stderr;

$app->cmd("env", $fresh->(), "NEEDX=1", $bead, "carton", "install", "--deployment");
isnt $app->exit_code, 0, "carton install --deployment fails";
like $app->stderr, qr/^Test::Fatal \(required by Bead-Test-Dyn-1\) isn't in cpanfile\.snapshot, and --deployment doesn't add it: Bead-Test-Dyn-1 asks for it when it's configured here, and didn't where the snapshot was made\. Run `carton install` to update the snapshot\.$/m, "... and says why" or diag $app->stderr;

done_testing;
