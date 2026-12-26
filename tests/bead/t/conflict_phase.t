# bead: a conflict says what a dist needs the module for when that isn't to run. Builder
# needs Tiny >= 2 only to build, Configurer only to configure, Runner to run, and the
# cpanfile holds Tiny below 2: the line for the dist says "to build", "to configure", or
# for the runtime requirement, nothing more.
# The releases come from a darkpan.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{BEAD_NO_AUDIT} = 1;

# $prereqs: { PREREQ_PM | BUILD_REQUIRES | CONFIGURE_REQUIRES => { module => version } }
sub release {
    my ($name, $module, $version, $prereqs) = @_;
    my $build = $dir->child("build/$name");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    my $args = join '', map { my $h = $prereqs->{$_}; ", $_ => { " . join(', ', map "'$_' => '$h->{$_}'", sort keys %$h) . " }" } sort keys %{ $prereqs || {} };
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path"$args);\n});
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name.tar.gz"), $name) == 0 or die;
}
sub index_of {
    my $text = "File: 02packages.details.txt\nLine-Count: " . @_ . "\n\n" . join '', map { sprintf("%-40s %s  %s\n", @$_[0, 1], "L/LO/LOCAL/$$_[2].tar.gz") } @_;
    $dir->child('darkpan/modules')->mkpath;
    gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
release("Bead-Test-Tiny-1", 'Bead::Test::Tiny', 1);
release("Bead-Test-Tiny-2", 'Bead::Test::Tiny', 2);
release("Bead-Test-Builder-1", 'Bead::Test::Builder', 1, { BUILD_REQUIRES => { 'Bead::Test::Tiny' => 2 } });
release("Bead-Test-Configurer-1", 'Bead::Test::Configurer', 1, { CONFIGURE_REQUIRES => { 'Bead::Test::Tiny' => 2 } });
release("Bead-Test-Runner-1", 'Bead::Test::Runner', 1, { PREREQ_PM => { 'Bead::Test::Tiny' => 2 } });
index_of(
    ['Bead::Test::Builder', 1, 'Bead-Test-Builder-1'],
    ['Bead::Test::Configurer', 1, 'Bead-Test-Configurer-1'],
    ['Bead::Test::Runner', 1, 'Bead-Test-Runner-1'],
    ['Bead::Test::Tiny', 2, 'Bead-Test-Tiny-2'],
);

# the dists build with Tiny 2; then the cpanfile holds Tiny below 2
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Bead::Test::Builder';\nrequires 'Bead::Test::Configurer';\nrequires 'Bead::Test::Runner';\n");
$app->cmd_ok($bead, "install");
for my $case (['Builder', ' to build'], ['Configurer', ' to configure'], ['Runner', '']) {
    my ($name, $purpose) = @$case;
    $app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Bead::Test::$name';\nrequires 'Bead::Test::Tiny', '< 2';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "install with $name fails";
    like $app->stderr, qr/^error: no version of Bead::Test::Tiny satisfies every requirement on it:\n  < 2 +the cpanfile\n  >= 2 +required by Bead-Test-$name-1$purpose\n/m, "required by $name" . ($purpose || ", with no phase: it's needed to run") or diag $app->stderr;
}

done_testing;
