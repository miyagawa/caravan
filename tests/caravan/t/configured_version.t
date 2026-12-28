# caravan: a dist that's no PAUSE path (here a tarball given by url) and has no META is named
# by the version its configure reports in MYMETA, not by its archive's name: a Makefile.PL
# whose VERSION_FROM EUMM can't read says version 0, and the build's lines, the snapshot,
# the summary and caravan list all say Foo-0 (PER-180)
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Caravan-Test-Unversioned-1');
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Unversioned", VERSION_FROM => "lib/Caravan/Test/Unversioned.pm");\n});
$build->child('lib/Caravan/Test/Unversioned.pm')->spew("package Caravan::Test::Unversioned;\nsub version { 1 }\n1;\n");
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-Unversioned-1.tar.gz'), "Caravan-Test-Unversioned-1") == 0 or die;
my $tarball = $dir->child('Caravan-Test-Unversioned-1.tar.gz');

$app->write_cpanfile("requires 'Caravan::Test::Unversioned', url => 'file:Caravan-Test-Unversioned-1.tar.gz';\n");
$app->run_ok('install', '-v');
like $app->stderr, qr/^Building Caravan-Test-Unversioned-0 \.\.\. OK$/m, "the build's line";
like $app->stderr, qr/^Built Caravan-Test-Unversioned-0$/m;
like $app->stderr, qr/^ \+ Caravan-Test-Unversioned 0$/m, "the summary";
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Unversioned-0$/m, "the snapshot";
$app->run_ok('list');
like $app->stdout, qr/^Caravan::Test::Unversioned \(0\)$/m, "caravan list";

# caravan lib install: the install record in the lib
my $lib = File::Temp::tempdir(CLEANUP => 1);
$app->run_ok('lib', 'install', '-L', $lib, "$tarball");
my ($json) = glob("$lib/lib/perl5/*/.meta/Caravan-Test-Unversioned-*/install.json");
ok $json, "the install record" or diag `find $lib`;
like $json, qr{/Caravan-Test-Unversioned-0/install\.json$}, "named by the configured version";

done_testing;
