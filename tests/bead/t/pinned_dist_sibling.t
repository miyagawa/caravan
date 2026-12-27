# bead: a module asked for at a version (Bead::Test::Pair@1) pins its dist's release for the
# dist's other packages too, outside a project (bead lib install, bead cpm install). A
# second target, or a dependency, that needs Bead::Test::Pair::Util used to be looked up on
# its own and got Bead-Test-Pair-2, so both releases' files went into the lib (cpm #228,
# #265). Now Pair-1 serves it, as it has Pair::Util. A package the pinned release lacks
# (Bead::Test::Pair::Extra) still comes from the release that has it. The releases come
# from a darkpan whose index has Pair at 1 and its other packages at 2.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{BEAD_NO_AUDIT} = 1;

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
release("Bead-Test-Pair-1", [], 'Bead::Test::Pair' => 1, 'Bead::Test::Pair::Util' => 1);
release("Bead-Test-Pair-2", [], 'Bead::Test::Pair' => 2, 'Bead::Test::Pair::Util' => 2, 'Bead::Test::Pair::Extra' => 2);
release("Bead-Test-PairUser-1", ['Bead::Test::Pair::Util' => 0], 'Bead::Test::PairUser' => 1);
my @index = ([qw(Bead::Test::Pair 1 Bead-Test-Pair-1)], [qw(Bead::Test::Pair::Extra 2 Bead-Test-Pair-2)], [qw(Bead::Test::Pair::Util 2 Bead-Test-Pair-2)]);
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
$app->cmd_ok($bead, qw(lib install -L), $lib, @mirror, 'Bead::Test::Pair@1', 'Bead::Test::Pair::Util');
is_deeply dists($lib), ['Bead-Test-Pair-1'], "bead lib install: one release of the dist" or diag $app->stderr;
is version_in($lib, 'Bead::Test::Pair::Util'), 1, "Pair::Util from Pair-1";

$lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_ok("env", "-u", "CI", $bead, qw(cpm install -L), $lib, '--mirror', "file://$dir/darkpan", 'Bead::Test::Pair@1', "$dir/darkpan/authors/id/L/LO/LOCAL/Bead-Test-PairUser-1.tar.gz");
is_deeply dists($lib), ['Bead-Test-Pair-1', 'Bead-Test-PairUser-1'], "bead cpm install: a dependency on Pair::Util gets Pair-1" or diag $app->stderr;
is version_in($lib, 'Bead::Test::Pair::Util'), 1, "Pair::Util from Pair-1";

$lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_ok($bead, qw(lib install -L), $lib, @mirror, 'Bead::Test::Pair@1', 'Bead::Test::Pair::Extra');
ok -f "$lib/lib/perl5/Bead/Test/Pair/Extra.pm", "a package Pair-1 lacks comes from Pair-2" or diag $app->stderr;

done_testing;
