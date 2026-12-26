# bead: a cpanfile from a pipe (`--cpanfile <(curl ...)`, cpm's way to install from a
# remote cpanfile, cpm #208) is read by `bead cpm install` and `bead cpanm --installdeps`, as
# cpm and cpanm read it. It used to fail with "reading /dev/fd/N: no such file". A project
# can't keep its cpanfile.snapshot next to a pipe, so the main CLI, carton and carmel say
# that instead.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
local $ENV{BEAD_NO_AUDIT} = 1;

# a darkpan with one release
my $build = $dir->child("build/Bead-Test-Piped-1");
$build->child('lib/Bead/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Piped", VERSION_FROM => "lib/Bead/Test/Piped.pm");\n});
$build->child('lib/Bead/Test/Piped.pm')->spew(qq{package Bead::Test::Piped;\nour \$VERSION = "1";\n1;\n});
my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $authors->child("Bead-Test-Piped-1.tar.gz"), "Bead-Test-Piped-1") == 0 or die;
$dir->child('darkpan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Bead::Test::Piped', 1, "L/LO/LOCAL/Bead-Test-Piped-1.tar.gz");
gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

# the command with --cpanfile <(...), through bash for the process substitution
my $piped = sub {
    my ($cmd, $cpanfile) = @_;
    $cpanfile //= "mirror 'file://$dir/darkpan'; requires 'Bead::Test::Piped';";
    $app->cmd("env", "-u", "CI", "bash", "-c", qq{$bead $cmd --cpanfile <(echo "$cpanfile")});
};

my $lib = File::Temp::tempdir(CLEANUP => 1);
$piped->("cpm install -L $lib");
is $app->exit_code, 0, "bead cpm install reads a piped cpanfile" or diag $app->stderr;
ok -f "$lib/lib/perl5/Bead/Test/Piped.pm", "and installs its requirements";

$lib = File::Temp::tempdir(CLEANUP => 1);
$piped->("cpanm -n -L $lib --mirror file://$dir/darkpan --mirror-only --installdeps .", "requires 'Bead::Test::Piped';");
is $app->exit_code, 0, "bead cpanm --installdeps reads one" or diag $app->stderr;
ok -f "$lib/lib/perl5/Bead/Test/Piped.pm", "and installs its requirements";

$piped->("install");
is $app->exit_code, 2, "bead install refuses one";
like $app->stderr, qr/isn't a regular file.*cpanfile\.snapshot goes next to it/s, "saying why";
unlike $app->stderr, qr/no such file/, "not that it's missing";

$piped->("carton install");
isnt $app->exit_code, 0, "bead carton install refuses one";
like $app->stderr, qr/isn't a regular file/, "saying why";

done_testing;
