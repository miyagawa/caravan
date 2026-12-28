# caravan: a module the cpanfile pins to a dist (`dist => 'X/Foo-1.tar.gz'`) keeps its other
# options: the dist is fetched from its `mirror =>`, not from the project's mirrors, even
# when those have an archive at the same PAUSE path, and built with its `env`. The module
# needn't be the dist's main one (PER-166)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);   # no build cached from another run
my $dir = $app->dir;

# a mirror at $name with an archive at LOCAL/Caravan-Test-DarkPinned-1.tar.gz that says it came from $name
sub darkpan {
    my ($name) = @_;
    my $build = $dir->child("build-$name/Caravan-Test-DarkPinned-1");
    $build->child('lib/Caravan/Test/DarkPinned')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::DarkPinned", VERSION => "1");\n}
        . qq{open my \$fh, ">>", "lib/Caravan/Test/DarkPinned/Part.pm" or die; print \$fh qq{\\\$Caravan::Test::DarkPinned::Part::ENV = "\$ENV{CARAVAN_TEST_PIN_ENV}";\\n};\n});
    $build->child('lib/Caravan/Test/DarkPinned/Part.pm')->spew(qq{package Caravan::Test::DarkPinned::Part;\nour \$VERSION = "1";\nour \$FROM = "$name";\n1;\n});
    my $root = $dir->child($name);
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child("build-$name"), "-czf", $authors->child("Caravan-Test-DarkPinned-1.tar.gz"), "Caravan-Test-DarkPinned-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Caravan::Test::DarkPinned::Part", 1, "L/LO/LOCAL/Caravan-Test-DarkPinned-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
darkpan('project');
darkpan('darkpan');

$app->write_cpanfile(<<'CF');
mirror 'file:project';
requires 'Caravan::Test::DarkPinned::Part', dist => 'LOCAL/Caravan-Test-DarkPinned-1.tar.gz', mirror => 'file:darkpan',
    env => { CARAVAN_TEST_PIN_ENV => 'set' };
CF

$app->run_ok('install');
$app->run_ok("exec", "perl", "-MCaravan::Test::DarkPinned::Part", "-e", 'print $Caravan::Test::DarkPinned::Part::FROM');
is $app->stdout, "darkpan", "built from the module's own mirror";
$app->run_ok("exec", "perl", "-MCaravan::Test::DarkPinned::Part", "-e", 'print $Caravan::Test::DarkPinned::Part::ENV');
is $app->stdout, "set", "with the module's env";

done_testing;
