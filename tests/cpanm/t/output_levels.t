# What caravan cpanm prints at each of cpanm's levels. cpanm's default shows each dist's
# steps ("--> Working on", "Configuring Foo-1.0 ... OK"); -q only what's up to date and what
# was installed; -v also the run's header and its searches, and wins over -q. caravan cpanm
# is the main CLI one level up: its default is caravan lib install -v, its -q the main CLI's
# default, its -v -vv. The summary and the stream differ: cpanm prints "2 distributions
# installed" on stdout, caravan "Installed 2 dists into DIR" on stderr.
use strict;
use Test::More;
use Path::Tiny ();
use IO::Compress::Gzip qw(gzip $GzipError);
use Caravan::Test;
use Caravan::Test::Cpanm;

# a mirror of two dists: Caravan::OlTop needs Caravan::OlDep
my $src = Path::Tiny->tempdir;
my $pan = Path::Tiny->tempdir;
my $authors = $pan->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
$pan->child('modules')->mkpath;
my $index = "File: 02packages.details.txt\nLine-Count: 2\n\n";
for (["OlDep", ""], ["OlTop", "PREREQ_PM => { 'Caravan::OlDep' => 0 },"]) {
    my ($name, $prereq) = @$_;
    my $dir = $src->child("Caravan-$name-0.01");
    $dir->child("lib/Caravan")->mkpath;
    $dir->child("lib/Caravan/$name.pm")->spew("package Caravan::$name;\nour \$VERSION = '0.01';\n1;\n");
    $dir->child("Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::$name', VERSION => '0.01', $prereq);\n");
    system("tar", "czf", $authors->child("Caravan-$name-0.01.tar.gz"), "-C", $src, "Caravan-$name-0.01") == 0 or die;
    $index .= sprintf("%-40s %s  L/LO/LOCAL/Caravan-%s-0.01.tar.gz\n", "Caravan::$name", "0.01", $name);
}
gzip \$index => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

local $Caravan::Test::Cpanm::AS_GIVEN = 1;
local $ENV{NODIAG} = 1;
# no tests: the steps are "Building Foo-1.0", not "Building and testing"
local $ENV{TEST};
my $home = $ENV{PERL_CPANM_HOME};
sub cpanm {
    my ($out, $err, $exit) = run("--mirror-only", "--mirror", "file://$pan", @_);
    is $exit, 0, "cpanm @_" or diag $out, $err;
    return $out . $err;
}

subtest 'default: each dist\'s steps' => sub {
    my $out = cpanm("-L", "$home/lib", "Caravan::OlTop");
    for my $d (qw(OlTop OlDep)) {
        like $out, qr/^--> Working on Caravan::$d$/m, "Working on Caravan::$d";
        like $out, qr/^Configuring Caravan-$d-0\.01 \.\.\. OK$/m, "Configuring Caravan-$d";
        like $out, qr/^Building Caravan-$d-0\.01 \.\.\. OK$/m, "Building Caravan-$d";
    }
    like $out, Caravan::Test::is_caravan() ? qr/^Installed 2 dists into /m : qr/^2 distributions installed$/m, "and what was installed";
    unlike $out, qr/ on perl \S+ built for /, "no header";

    $out = cpanm("-L", "$home/lib", "Caravan::OlTop");
    like $out, qr/^Caravan::OlTop is up to date\. \(0\.01\)$/m, "up to date";
};

subtest '-q: only what\'s up to date and what was installed' => sub {
    my $out = cpanm("-q", "-L", "$home/lib", "Caravan::OlTop");
    like $out, qr/^Caravan::OlTop is up to date\. \(0\.01\)$/m, "up to date";

    $out = cpanm("-q", "-L", "$home/lib-q", "Caravan::OlTop");
    unlike $out, qr/Working on|Configuring|Building/, "no steps";
    like $out, Caravan::Test::is_caravan() ? qr/^Installed 2 dists into /m : qr/^2 distributions installed$/m, "what was installed";
};

subtest '-v: the header too; it wins over -q' => sub {
    for my $opts (["-v"], ["-q", "-v"], ["-v", "-q"]) {
        my $out = cpanm(@$opts, "-L", "$home/lib", "Caravan::OlTop");
        like $out, qr/^(?:cpanm \(App::cpanminus\)|caravan) \S+ on perl \S+ built for \S+$/m, "the header (@$opts)";
        like $out, qr/^Work directory is /m, "the work directory";
        like $out, qr/^Caravan::OlTop is up to date\. \(0\.01\)$/m, "up to date";
    }
};

done_testing;
