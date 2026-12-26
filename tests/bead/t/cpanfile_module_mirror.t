# bead: a module's `mirror =>` option without `dist` looks the module up in that mirror's
# index first (cpanminus #607)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Bead-Test-OwnMirror-1');
$build->child('lib/Bead/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::OwnMirror", VERSION_FROM => "lib/Bead/Test/OwnMirror.pm");\n});
$build->child('lib/Bead/Test/OwnMirror.pm')->spew(qq{package Bead::Test::OwnMirror;\nour \$VERSION = "1";\n1;\n});
my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $authors->child("Bead-Test-OwnMirror-1.tar.gz"), "Bead-Test-OwnMirror-1") == 0 or die;
$dir->child('darkpan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::Test::OwnMirror", 1, "L/LO/LOCAL/Bead-Test-OwnMirror-1.tar.gz");
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

$app->write_cpanfile("requires 'Bead::Test::OwnMirror', mirror => 'file:darkpan';\n");
$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
like $dir->child('cpanfile.snapshot')->slurp, qr{pathname: L/LO/LOCAL/Bead-Test-OwnMirror-1\.tar\.gz}, "found on the module's mirror";
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::OwnMirror", "-e", 'print $Bead::Test::OwnMirror::VERSION');
is $app->stdout, "1";

# nothing built or downloaded yet (another machine): the snapshot's release downloads from
# that mirror too
$dir->child('.state')->remove_tree({ safe => 0 });
$dir->child('local')->remove_tree({ safe => 0 });
$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::OwnMirror", "-e", 'print $Bead::Test::OwnMirror::VERSION');
is $app->stdout, "1";

done_testing;
