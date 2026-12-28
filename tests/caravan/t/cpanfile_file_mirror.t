# caravan: a relative file: mirror written in the cpanfile (`mirror 'file:darkpan'`, and a
# module's `dist => ..., mirror => 'file:...'` options) is read from the directory of the
# cpanfile's real path, as its file: urls are (PER-189, PER-178)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);   # no build cached from another run
my $dir = $app->dir;

# a darkpan at common/$mirror with one release of $module
sub darkpan {
    my ($mirror, $name, $module) = @_;
    my $build = $dir->child("build/$name-1");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\n1;\n});
    my $root = $dir->child("common/$mirror");
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name-1.tar.gz"), "$name-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", $module, 1, "L/LO/LOCAL/$name-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
darkpan('darkpan', 'Caravan-Test-Mirrored', 'Caravan::Test::Mirrored');
darkpan('other pan', 'Caravan-Test-Optioned', 'Caravan::Test::Optioned');

# app/cpanfile is a link to common/cpanfile: file:darkpan is common/darkpan, not app/darkpan
$dir->child('common/cpanfile')->spew(<<'CF');
mirror 'file:darkpan';
requires 'Caravan::Test::Mirrored';
requires 'Caravan::Test::Optioned', dist => 'LOCAL/Caravan-Test-Optioned-1.tar.gz', mirror => 'file:other%20pan';
CF
$dir->child('app')->mkpath;
symlink "../common/cpanfile", $dir->child('app/cpanfile') or die $!;

$app->run_in_dir('app', 'install');
is $app->exit_code, 0, "installs from the mirrors next to the real cpanfile" or diag $app->stderr;
for my $m (qw(Caravan::Test::Mirrored Caravan::Test::Optioned)) {
    $app->run_in_dir('app', "exec", "perl", "-M$m", "-e", "print \$${m}::VERSION");
    is $app->stdout, "1", "$m from its mirror";
}

done_testing;
