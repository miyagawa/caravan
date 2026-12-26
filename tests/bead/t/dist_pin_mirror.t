# bead: a module the cpanfile pins to a dist (`dist => 'X/Foo-1.tar.gz'`) keeps its other
# options: the dist is fetched from its `mirror =>`, not from the project's mirrors, even
# when those have an archive at the same PAUSE path, and built with its `env`. The module
# needn't be the dist's main one (PER-166)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);   # no build cached from another run
my $dir = $app->dir;

# a mirror at $name with an archive at LOCAL/Bead-Test-DarkPinned-1.tar.gz that says it came from $name
sub darkpan {
    my ($name) = @_;
    my $build = $dir->child("build-$name/Bead-Test-DarkPinned-1");
    $build->child('lib/Bead/Test/DarkPinned')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::DarkPinned", VERSION => "1");\n}
        . qq{open my \$fh, ">>", "lib/Bead/Test/DarkPinned/Part.pm" or die; print \$fh qq{\\\$Bead::Test::DarkPinned::Part::ENV = "\$ENV{BEAD_TEST_PIN_ENV}";\\n};\n});
    $build->child('lib/Bead/Test/DarkPinned/Part.pm')->spew(qq{package Bead::Test::DarkPinned::Part;\nour \$VERSION = "1";\nour \$FROM = "$name";\n1;\n});
    my $root = $dir->child($name);
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child("build-$name"), "-czf", $authors->child("Bead-Test-DarkPinned-1.tar.gz"), "Bead-Test-DarkPinned-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::Test::DarkPinned::Part", 1, "L/LO/LOCAL/Bead-Test-DarkPinned-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
darkpan('project');
darkpan('darkpan');

$app->write_cpanfile(<<'CF');
mirror 'file:project';
requires 'Bead::Test::DarkPinned::Part', dist => 'LOCAL/Bead-Test-DarkPinned-1.tar.gz', mirror => 'file:darkpan',
    env => { BEAD_TEST_PIN_ENV => 'set' };
CF

$app->cmd_ok($bead, 'install');
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::DarkPinned::Part", "-e", 'print $Bead::Test::DarkPinned::Part::FROM');
is $app->stdout, "darkpan", "built from the module's own mirror";
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::DarkPinned::Part", "-e", 'print $Bead::Test::DarkPinned::Part::ENV');
is $app->stdout, "set", "with the module's env";

done_testing;
