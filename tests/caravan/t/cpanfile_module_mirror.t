# caravan: a module's `mirror =>` option without `dist` looks the module up in that mirror's
# index first (cpanminus #607)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Caravan-Test-OwnMirror-1');
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::OwnMirror", VERSION_FROM => "lib/Caravan/Test/OwnMirror.pm");\n});
$build->child('lib/Caravan/Test/OwnMirror.pm')->spew(qq{package Caravan::Test::OwnMirror;\nour \$VERSION = "1";\n1;\n});
my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $authors->child("Caravan-Test-OwnMirror-1.tar.gz"), "Caravan-Test-OwnMirror-1") == 0 or die;
$dir->child('darkpan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Caravan::Test::OwnMirror", 1, "L/LO/LOCAL/Caravan-Test-OwnMirror-1.tar.gz");
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

$app->write_cpanfile("requires 'Caravan::Test::OwnMirror', mirror => 'file:darkpan';\n");
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;
like $dir->child('cpanfile.snapshot')->slurp, qr{pathname: L/LO/LOCAL/Caravan-Test-OwnMirror-1\.tar\.gz}, "found on the module's mirror";
$app->run_ok("exec", "perl", "-MCaravan::Test::OwnMirror", "-e", 'print $Caravan::Test::OwnMirror::VERSION');
is $app->stdout, "1";

# nothing built or downloaded yet (another machine): the snapshot's release downloads from
# that mirror too
$dir->child('.state')->remove_tree({ safe => 0 });
$dir->child('local')->remove_tree({ safe => 0 });
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;
$app->run_ok("exec", "perl", "-MCaravan::Test::OwnMirror", "-e", 'print $Caravan::Test::OwnMirror::VERSION');
is $app->stdout, "1";

done_testing;
