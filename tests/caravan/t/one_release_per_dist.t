# caravan: the project resolver picks one release of each dist. The snapshot pins
# Caravan-Test-Tiny-1 for Caravan::Test::Loose (any version); then a new requirement,
# Caravan::Test::Strict, needs Tiny >= 2. The snapshot used to get both Tiny-1 and Tiny-2, and
# Tiny 1 loaded first. Now Tiny-2 replaces the pin for both. And when no release can satisfy
# everyone (the cpanfile pins Tiny-1), install fails, naming the module and its requirers.
# The releases come from a darkpan.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;
my $snapshot = sub { $dir->child('cpanfile.snapshot')->slurp };
local $ENV{CARAVAN_NO_AUDIT} = 1;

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
release("Caravan-Test-Tiny-1", 'Caravan::Test::Tiny', 1);
release("Caravan-Test-Tiny-2", 'Caravan::Test::Tiny', 2);
release("Caravan-Test-Loose-1", 'Caravan::Test::Loose', 1, ['Caravan::Test::Tiny' => 0]);
release("Caravan-Test-Strict-1", 'Caravan::Test::Strict', 1, ['Caravan::Test::Tiny' => 2]);

index_of(['Caravan::Test::Loose', 1, 'Caravan-Test-Loose-1'], ['Caravan::Test::Tiny', 1, 'Caravan-Test-Tiny-1']);
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Loose';\n");
$app->run_ok("install");
like $snapshot->(), qr/^  Caravan-Test-Tiny-1$/m, "the snapshot pins Tiny-1";

# Tiny 2 is out, and Strict needs it
index_of(['Caravan::Test::Loose', 1, 'Caravan-Test-Loose-1'], ['Caravan::Test::Strict', 1, 'Caravan-Test-Strict-1'], ['Caravan::Test::Tiny', 2, 'Caravan-Test-Tiny-2']);
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Loose';\nrequires 'Caravan::Test::Strict';\n");
$app->run_ok("install");
like $snapshot->(), qr/^  Caravan-Test-Tiny-2$/m, "Tiny-2 for Strict";
unlike $snapshot->(), qr/^  Caravan-Test-Tiny-1$/m, "and Tiny-1 is gone";
$app->run_ok("exec", "perl", "-MCaravan::Test::Tiny", "-e", 'print $Caravan::Test::Tiny::VERSION');
is $app->stdout, "2", "Tiny 2 loads";

# again, with the snapshot that has Tiny-2: nothing changes
$app->run_ok("install");
like $snapshot->(), qr/^  Caravan-Test-Tiny-2$/m, "a second install keeps it";

# the cpanfile pins Tiny-1: no release satisfies Strict and the pin
$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Loose';\nrequires 'Caravan::Test::Strict';\nrequires 'Caravan::Test::Tiny', dist => 'LOCAL/Caravan-Test-Tiny-1.tar.gz';\n");
my $before = $snapshot->();
$app->run("install");
isnt $app->exit_code, 0, "install with the pin fails";
like $app->stderr, qr/no version of Caravan::Test::Tiny satisfies every requirement on it/, "names the module";
like $app->stderr, qr/>= 2\s+required by Caravan-Test-Strict-1/, "and who needs which range";
like $app->stderr, qr/the cpanfile pins it to Caravan-Test-Tiny-1, which has Caravan::Test::Tiny 1/, "and the release the pin allows";
is $snapshot->(), $before, "the snapshot isn't written";

done_testing;
