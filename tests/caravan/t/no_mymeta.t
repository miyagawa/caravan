# caravan: a dist whose configure writes no MYMETA is installed without its dependencies, and
# the main CLI says so once, without -v. It used to show only with -v, and twice (cpm #234).
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{CARAVAN_NO_AUDIT} = 1;

# a darkpan with one release
my $build = $dir->child("build/Caravan-Test-NoMyDep-1");
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::NoMyDep", VERSION_FROM => "lib/Caravan/Test/NoMyDep.pm");\n});
$build->child('lib/Caravan/Test/NoMyDep.pm')->spew(qq{package Caravan::Test::NoMyDep;\nour \$VERSION = "1";\n1;\n});
my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $authors->child("Caravan-Test-NoMyDep-1.tar.gz"), "Caravan-Test-NoMyDep-1") == 0 or die;
$dir->child('darkpan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::NoMyDep', 1, "L/LO/LOCAL/Caravan-Test-NoMyDep-1.tar.gz");
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

# a dist whose configure writes no MYMETA: its dependencies are left out, said once
my $nomy = $dir->child("build/NoMy-0.01");
$nomy->child('lib')->mkpath;
$nomy->child('lib/NoMy.pm')->spew("package NoMy;\nour \$VERSION = '0.01';\n1;\n");
$nomy->child('Makefile.PL')->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'NoMy', VERSION => '0.01', NO_MYMETA => 1, NO_META => 1, PREREQ_PM => { 'Caravan::Test::NoMyDep' => 0 });\n");
system("tar", "-C", $dir->child('build'), "-czf", $dir->child("NoMy-0.01.tar.gz"), "NoMy-0.01") == 0 or die;
for my $v ([], ['-v']) {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run_ok(qw(lib install --reinstall -L), $lib, @$v, '-i', "file://$dir/darkpan", $dir->child("NoMy-0.01.tar.gz"));
    my @warned = $app->stderr =~ /^! NoMy-0\.01: No MYMETA file is found after configure/mg;
    is scalar(@warned), 1, "caravan lib install @$v: the missing MYMETA is said once" or diag $app->stderr;
}

done_testing;
