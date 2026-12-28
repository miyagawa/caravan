# bead: a relative file: mirror written in the cpanfile (`mirror 'file:darkpan'`, and a
# module's `mirror => 'file:...'` option) is read from the directory of the cpanfile's real
# path by bead install --local too (t/cpanfile_file_mirror.t has plain bead install); an
# index directory on bead lib install's command line stays relative to the working
# directory. From what tests/bead/t/cpm_cpanfile_file_mirror.t checked through
# `bead cpm install`.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;

# a darkpan at $at with one release of $module
sub darkpan {
    my ($at, $name, $module) = @_;
    my $build = $dir->child("build/$name-1");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\n1;\n});
    my $root = $dir->child($at);
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name-1.tar.gz"), "$name-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", $module, 1, "L/LO/LOCAL/$name-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
darkpan('common/darkpan', 'Bead-Test-CpmMirrored', 'Bead::Test::CpmMirrored');
darkpan('common/other pan', 'Bead-Test-CpmOptioned', 'Bead::Test::CpmOptioned');
darkpan('app/cli pan', 'Bead-Test-CpmCli', 'Bead::Test::CpmCli');

# app/cpanfile is a link to common/cpanfile: file:darkpan is common/darkpan, not app/darkpan
$dir->child('common/cpanfile')->spew(<<'CF');
mirror 'file:darkpan';
requires 'Bead::Test::CpmMirrored';
requires 'Bead::Test::CpmOptioned', dist => 'LOCAL/Bead-Test-CpmOptioned-1.tar.gz', mirror => 'file:other%20pan';
CF
$dir->child('app')->mkpath;
symlink "../common/cpanfile", $dir->child('app/cpanfile') or die $!;

$app->run_in_dir('app', 'install', '--local');
is $app->exit_code, 0, "installs from the mirrors next to the real cpanfile" or diag $app->stderr;
my $local = $dir->child('app/local');
is installed_version($local, 'Bead-Test-CpmMirrored'), "1", "the cpanfile's mirror";
is installed($local)->{'Bead-Test-CpmMirrored-1'}{pathname}, 'L/LO/LOCAL/Bead-Test-CpmMirrored-1.tar.gz';
ok module_file($local, 'Bead::Test::CpmMirrored');
is installed_version($local, 'Bead-Test-CpmOptioned'), "1", "a module's mirror option";
ok module_file($local, 'Bead::Test::CpmOptioned');

# an index on the command line: from the working directory
$app->run_in_dir('app', 'lib', 'install', '-L', 'lib', '--default-index', 'cli pan', 'Bead::Test::CpmCli');
is $app->exit_code, 0, "--default-index DIR is relative to the working directory" or diag $app->stderr;
my $lib = $dir->child('app/lib');
is installed_version($lib, 'Bead-Test-CpmCli'), "1", "installed from it";
is installed($lib)->{'Bead-Test-CpmCli-1'}{pathname}, 'L/LO/LOCAL/Bead-Test-CpmCli-1.tar.gz';
ok module_file($lib, 'Bead::Test::CpmCli');

done_testing;
