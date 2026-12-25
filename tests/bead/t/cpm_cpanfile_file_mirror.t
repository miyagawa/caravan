# bead: `bead cpm install` reads a relative file: mirror written in the cpanfile (`mirror
# 'file:darkpan'`, and a module's `mirror => 'file:...'` option) from the directory of the
# cpanfile's real path, as bead install does (t/cpanfile_file_mirror.t); --mirror on the
# command line stays relative to the working directory
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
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

my $lib = File::Temp::tempdir(CLEANUP => 1);
$app->cmd_in_dir('app', "env", "-u", "CI", $bead, 'cpm', 'install', '-L', $lib);
is $app->exit_code, 0, "installs from the mirrors next to the real cpanfile" or diag $app->stderr;
ok -f "$lib/lib/perl5/Bead/Test/CpmMirrored.pm", "the cpanfile's mirror";
ok -f "$lib/lib/perl5/Bead/Test/CpmOptioned.pm", "a module's mirror option";

# --mirror: from the working directory
$app->cmd_in_dir('app', "env", "-u", "CI", $bead, 'cpm', 'install', '-L', $lib, '--mirror', 'file:cli%20pan', '--mirror-only', 'Bead::Test::CpmCli');
is $app->exit_code, 0, "--mirror is relative to the working directory" or diag $app->stderr;
ok -f "$lib/lib/perl5/Bead/Test/CpmCli.pm", "installed from it";

done_testing;
