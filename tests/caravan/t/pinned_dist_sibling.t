# caravan: a module asked for at a version (Caravan::Test::Pair@1) pins its dist's release for the
# dist's other packages too, outside a project (caravan lib install, caravan cpm install). A
# second target, or a dependency, that needs Caravan::Test::Pair::Util used to be looked up on
# its own and got Caravan-Test-Pair-2, so both releases' files went into the lib (cpm #228,
# #265). Now Pair-1 serves it, as it has Pair::Util. A package the pinned release lacks
# (Caravan::Test::Pair::Extra) still comes from the release that has it. The releases come
# from a darkpan whose index has Pair at 1 and its other packages at 2.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{CARAVAN_NO_AUDIT} = 1;

# a release with the packages given (name => version), the first its main module
sub release {
    my ($name, $prereqs, @pkgs) = @_;
    my $build = $dir->child("build/$name");
    my $main;
    while (my ($module, $version) = splice @pkgs, 0, 2) {
        (my $path = "lib/$module.pm") =~ s{::}{/}g;
        $main //= [$module, $path];
        $build->child($path)->parent->mkpath;
        $build->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    }
    my $req = join ', ', map "'$_'", @{ $prereqs || [] };
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$main->[0]", VERSION_FROM => "$main->[1]", PREREQ_PM => { $req });\n});
    my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name.tar.gz"), $name) == 0 or die;
}
release("Caravan-Test-Pair-1", [], 'Caravan::Test::Pair' => 1, 'Caravan::Test::Pair::Util' => 1);
release("Caravan-Test-Pair-2", [], 'Caravan::Test::Pair' => 2, 'Caravan::Test::Pair::Util' => 2, 'Caravan::Test::Pair::Extra' => 2);
release("Caravan-Test-PairUser-1", ['Caravan::Test::Pair::Util' => 0], 'Caravan::Test::PairUser' => 1);
my @index = ([qw(Caravan::Test::Pair 1 Caravan-Test-Pair-1)], [qw(Caravan::Test::Pair::Extra 2 Caravan-Test-Pair-2)], [qw(Caravan::Test::Pair::Util 2 Caravan-Test-Pair-2)]);
my $text = "File: 02packages.details.txt\nLine-Count: " . @index . "\n\n" . join '', map { sprintf("%-40s %s  %s\n", @$_[0, 1], "L/LO/LOCAL/$$_[2].tar.gz") } @index;
$dir->child('darkpan/modules')->mkpath;
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;
my @mirror = ('-i', "file://$dir/darkpan");

# the dists recorded in a lib's .meta
sub dists {
    my $lib = shift;
    [sort map { m{/([^/]+)$} } glob "$lib/lib/perl5/*/.meta/*"];
}
sub version_in {
    my ($lib, $module) = @_;
    (my $path = "$module.pm") =~ s{::}{/}g;
    my ($v) = Path::Tiny::path("$lib/lib/perl5/$path")->slurp =~ /VERSION = "(\w+)"/;
    $v;
}

my $lib = File::Temp::tempdir(CLEANUP => 1);
$app->run_ok(qw(lib install -L), $lib, @mirror, 'Caravan::Test::Pair@1', 'Caravan::Test::Pair::Util');
is_deeply dists($lib), ['Caravan-Test-Pair-1'], "caravan lib install: one release of the dist" or diag $app->stderr;
is version_in($lib, 'Caravan::Test::Pair::Util'), 1, "Pair::Util from Pair-1";

$lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_ok("env", "-u", "CI", $caravan, qw(cpm install -L), $lib, '--mirror', "file://$dir/darkpan", 'Caravan::Test::Pair@1', "$dir/darkpan/authors/id/L/LO/LOCAL/Caravan-Test-PairUser-1.tar.gz");
is_deeply dists($lib), ['Caravan-Test-Pair-1', 'Caravan-Test-PairUser-1'], "caravan cpm install: a dependency on Pair::Util gets Pair-1" or diag $app->stderr;
is version_in($lib, 'Caravan::Test::Pair::Util'), 1, "Pair::Util from Pair-1";

$lib = File::Temp::tempdir(CLEANUP => 1);
$app->run_ok(qw(lib install -L), $lib, @mirror, 'Caravan::Test::Pair@1', 'Caravan::Test::Pair::Extra');
ok -f "$lib/lib/perl5/Caravan/Test/Pair/Extra.pm", "a package Pair-1 lacks comes from Pair-2" or diag $app->stderr;

done_testing;
