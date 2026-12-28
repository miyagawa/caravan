# caravan: "==> Found dependencies: ..." (cpanm's diag) is printed by `caravan lib install -v`,
# not without -v, nor with -q; the dependencies are installed either way.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
$app->path("Dist/lib/Caravan_FoundDeps.pm")->spew("package Caravan_FoundDeps;\nour \$VERSION = '0.01';\n1;\n");
$app->path("Dist/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan_FoundDeps', VERSION => '0.01', PREREQ_PM => { 'Try::Tiny' => 0 });\n");

$app->run_ok("lib", "install", "-v", "-L", "l1", "./Dist");
like $app->stdout . $app->stderr, qr/^==> Found dependencies: Try::Tiny$/m, "printed with -v";
ok installed_version($app->dir->child("l1"), "Try-Tiny"), "and the dependency installed";
is installed_version($app->dir->child("l1"), "Caravan_FoundDeps"), "0.01";

$app->run_ok("lib", "install", "-L", "l2", "./Dist");
unlike $app->stdout . $app->stderr, qr/Found dependencies/, "not without -v";
ok installed_version($app->dir->child("l2"), "Try-Tiny"), "the dependency installed";
is installed_version($app->dir->child("l2"), "Caravan_FoundDeps"), "0.01";

$app->run_ok("lib", "install", "-q", "-v", "-L", "l3", "./Dist");
unlike $app->stdout . $app->stderr, qr/Found dependencies/, "not with -q";
ok installed_version($app->dir->child("l3"), "Try-Tiny"), "the dependency installed";

done_testing;
