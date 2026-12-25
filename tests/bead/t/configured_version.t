# bead: a dist that's no PAUSE path (here a tarball given by url) and has no META is named
# by the version its configure reports in MYMETA, not by its archive's name: a Makefile.PL
# whose VERSION_FROM EUMM can't read says version 0, and the build's lines, the snapshot,
# the summary and bead list all say Foo-0 (PER-180)
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Bead-Test-Unversioned-1');
$build->child('lib/Bead/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Unversioned", VERSION_FROM => "lib/Bead/Test/Unversioned.pm");\n});
$build->child('lib/Bead/Test/Unversioned.pm')->spew("package Bead::Test::Unversioned;\nsub version { 1 }\n1;\n");
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-Unversioned-1.tar.gz'), "Bead-Test-Unversioned-1") == 0 or die;
my $tarball = $dir->child('Bead-Test-Unversioned-1.tar.gz');

$app->write_cpanfile("requires 'Bead::Test::Unversioned', url => 'file:Bead-Test-Unversioned-1.tar.gz';\n");
$app->cmd_ok($bead, 'install', '-v');
like $app->stderr, qr/^Building Bead-Test-Unversioned-0 \.\.\. OK$/m, "the build's line";
like $app->stderr, qr/^Built Bead-Test-Unversioned-0$/m;
like $app->stderr, qr/^ \+ Bead-Test-Unversioned 0$/m, "the summary";
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Unversioned-0$/m, "the snapshot";
$app->cmd_ok($bead, 'list');
like $app->stdout, qr/^Bead::Test::Unversioned \(0\)$/m, "bead list";

# cpm: the install record in the lib
my $lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_ok("env", "-u", "CI", $bead, 'cpm', 'install', '-L', $lib, $tarball);
my ($json) = glob("$lib/lib/perl5/*/.meta/Bead-Test-Unversioned-*/install.json");
ok $json, "cpm's install record" or diag `find $lib`;
like $json, qr{/Bead-Test-Unversioned-0/install\.json$}, "named by the configured version";

# cpanm: its line, as cpanm prints it
$lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_ok($bead, 'cpanm', '-L', $lib, $tarball);
like $app->stdout . $app->stderr, qr/^Successfully installed Bead-Test-Unversioned-0$/m, "cpanm's line";

done_testing;
