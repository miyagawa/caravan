# caravan: --frozen (with --local too) and a dist that asks, when it's configured, for a
# module the snapshot doesn't pin: the error says that's why (Carton #252)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

# Caravan::Test::Dyn needs Test::Fatal only when NEEDX is set
my $root = $dir->child('build/Caravan-Test-Dyn-1');
$root->child('lib/Caravan/Test')->mkpath;
$root->child('lib/Caravan/Test/Dyn.pm')->spew(qq{package Caravan::Test::Dyn;\nour \$VERSION = "1";\n1;\n});
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::Dyn", VERSION_FROM => "lib/Caravan/Test/Dyn.pm", PREREQ_PM => { $ENV{NEEDX} ? ("Test::Fatal" => 0) : () });
PL
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-Dyn-1.tar.gz'), "Caravan-Test-Dyn-1") == 0 or die;
$app->write_cpanfile("requires 'Caravan::Test::Dyn', url => 'file:Caravan-Test-Dyn-1.tar.gz';\n");
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;
unlike $dir->child('cpanfile.snapshot')->slurp, qr/Test::Fatal/, "the snapshot has no Test::Fatal";

# built again, elsewhere, with NEEDX set
my $n = 0;
my $fresh = sub { "CARAVAN_HOME=" . $dir->child(".state/home-" . ++$n) };

$app->cmd("env", $fresh->(), "NEEDX=1", $caravan, "install", "--frozen");
isnt $app->exit_code, 0, "install --frozen fails";
like $app->stderr, qr/^error: Test::Fatal \(required by Caravan-Test-Dyn-1\) isn't in cpanfile\.snapshot, so it can't be installed with --frozen: Caravan-Test-Dyn-1 asks for it when it's configured here, and didn't where the snapshot was made\. Run `caravan install` without --frozen to add it, and commit the snapshot$/m, "... and says why" or diag $app->stderr;

# with --local (caravan carton install --deployment) too
$app->cmd("env", $fresh->(), "NEEDX=1", $caravan, "install", "--frozen", "--local");
isnt $app->exit_code, 0, "install --frozen --local fails";
like $app->stderr, qr/^error: Test::Fatal \(required by Caravan-Test-Dyn-1\) isn't in cpanfile\.snapshot, so it can't be installed with --frozen: /m, "... and says why" or diag $app->stderr;

done_testing;
