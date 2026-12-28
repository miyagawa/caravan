# caravan: a cpanfile from a pipe (`--cpanfile <(curl ...)`, cpm's way to install from a
# remote cpanfile, cpm #208) is refused with why: a project can't keep its
# cpanfile.snapshot next to a pipe. It used to fail with "reading /dev/fd/N: no such
# file". `caravan cpm install --cpanfile` is caravan install --local --cpanfile, and says the same.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{CARAVAN_NO_AUDIT} = 1;

# a darkpan with one release
my $build = $dir->child("build/Caravan-Test-Piped-1");
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Piped", VERSION_FROM => "lib/Caravan/Test/Piped.pm");\n});
$build->child('lib/Caravan/Test/Piped.pm')->spew(qq{package Caravan::Test::Piped;\nour \$VERSION = "1";\n1;\n});
my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $authors->child("Caravan-Test-Piped-1.tar.gz"), "Caravan-Test-Piped-1") == 0 or die;
$dir->child('darkpan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Piped', 1, "L/LO/LOCAL/Caravan-Test-Piped-1.tar.gz");
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

# the command with --cpanfile <(...), through bash for the process substitution
my $piped = sub {
    my ($cmd, $cpanfile) = @_;
    $cpanfile //= "mirror 'file://$dir/darkpan'; requires 'Caravan::Test::Piped';";
    $app->cmd("env", "-u", "CI", "bash", "-c", qq{$caravan $cmd --cpanfile <(echo "$cpanfile")});
};

$piped->("install");
is $app->exit_code, 2, "caravan install refuses one";
like $app->stderr, qr/isn't a regular file.*cpanfile\.snapshot goes next to it/s, "saying why";
unlike $app->stderr, qr/no such file/, "not that it's missing";

$piped->("cpm install");
is $app->exit_code, 2, "caravan cpm install too";
like $app->stderr, qr/isn't a regular file/, "saying why";

done_testing;
