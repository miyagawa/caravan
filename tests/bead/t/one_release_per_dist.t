# bead: the project resolver picks one release of each dist. The snapshot pins
# Bead-Test-Tiny-1 for Bead::Test::Loose (any version); then a new requirement,
# Bead::Test::Strict, needs Tiny >= 2. The snapshot used to get both Tiny-1 and Tiny-2, and
# Tiny 1 loaded first. Now Tiny-2 replaces the pin for both. And when no release can satisfy
# everyone (the cpanfile pins Tiny-1), install fails, naming the module and its requirers.
# The releases come from a darkpan.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
my $snapshot = sub { $dir->child('cpanfile.snapshot')->slurp };
local $ENV{BEAD_NO_AUDIT} = 1;

sub release {
    my ($name, $module, $version, $prereqs) = @_;
    my $build = $dir->child("build/$name");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    my $req = join ', ', map "'$_'", @{ $prereqs || [] };
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path", PREREQ_PM => { $req });\n});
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
release("Bead-Test-Loose-1", 'Bead::Test::Loose', 1, ['Bead::Test::Tiny' => 0]);
release("Bead-Test-Strict-1", 'Bead::Test::Strict', 1, ['Bead::Test::Tiny' => 2]);

index_of(['Bead::Test::Loose', 1, 'Bead-Test-Loose-1'], ['Bead::Test::Tiny', 1, 'Bead-Test-Tiny-1']);
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Bead::Test::Loose';\n");
$app->cmd_ok($bead, "install");
like $snapshot->(), qr/^  Bead-Test-Tiny-1$/m, "the snapshot pins Tiny-1";

# Tiny 2 is out, and Strict needs it
index_of(['Bead::Test::Loose', 1, 'Bead-Test-Loose-1'], ['Bead::Test::Strict', 1, 'Bead-Test-Strict-1'], ['Bead::Test::Tiny', 2, 'Bead-Test-Tiny-2']);
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Bead::Test::Loose';\nrequires 'Bead::Test::Strict';\n");
$app->cmd_ok($bead, "install");
like $snapshot->(), qr/^  Bead-Test-Tiny-2$/m, "Tiny-2 for Strict";
unlike $snapshot->(), qr/^  Bead-Test-Tiny-1$/m, "and Tiny-1 is gone";
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::Tiny", "-e", 'print $Bead::Test::Tiny::VERSION');
is $app->stdout, "2", "Tiny 2 loads";

# again, with the snapshot that has Tiny-2: nothing changes
$app->cmd_ok($bead, "install");
like $snapshot->(), qr/^  Bead-Test-Tiny-2$/m, "a second install keeps it";

# the cpanfile pins Tiny-1: no release satisfies Strict and the pin
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Bead::Test::Loose';\nrequires 'Bead::Test::Strict';\nrequires 'Bead::Test::Tiny', dist => 'LOCAL/Bead-Test-Tiny-1.tar.gz';\n");
my $before = $snapshot->();
$app->cmd($bead, "install");
isnt $app->exit_code, 0, "install with the pin fails";
like $app->stderr, qr/no version of Bead::Test::Tiny satisfies every requirement on it/, "names the module";
like $app->stderr, qr/>= 2\s+required by Bead-Test-Strict-1/, "and who needs which range";
like $app->stderr, qr/the cpanfile pins it to Bead-Test-Tiny-1, which has Bead::Test::Tiny 1/, "and the release the pin allows";
is $snapshot->(), $before, "the snapshot isn't written";

done_testing;
