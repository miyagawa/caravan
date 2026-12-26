# bead: BEAD_MIRROR is the mirror a run uses when nothing names one (cpm PR #205): in
# place of CPAN for bead cpanm, bead cpm, bead lib install and a project without a
# cpanfile `mirror` line. --mirror wins over it.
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
darkpan('envpan', 'Bead-Test-EnvMirrored', 'Bead::Test::EnvMirrored');
darkpan('otherpan', 'Bead-Test-EnvOther', 'Bead::Test::EnvOther');

delete local $ENV{PERL_CPANM_OPT};
# a directory, taken against the working directory
local $ENV{BEAD_MIRROR} = "envpan";

subtest 'bead cpanm' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd($bead, 'cpanm', '-n', '--mirror-only', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 0, "installs from BEAD_MIRROR" or diag $app->stdout, $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvMirrored.pm";

    $app->cmd($bead, 'cpanm', '-n', '--mirror-only', '--mirror', $dir->child('otherpan'), '-L', $lib, 'Bead::Test::EnvOther', 'Bead::Test::EnvMirrored');
    isnt $app->exit_code, 0, "--mirror replaces it";
    ok -f "$lib/lib/perl5/Bead/Test/EnvOther.pm", "the --mirror's module";
    like $app->stdout . $app->stderr, qr/Bead::Test::EnvMirrored/, "BEAD_MIRROR's isn't found";
};

subtest 'bead cpm' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "-u", "CI", $bead, 'cpm', 'install', '--mirror-only', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 0, "installs from BEAD_MIRROR" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvMirrored.pm";
};

subtest 'bead lib install' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd($bead, 'lib', 'install', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 0, "installs from BEAD_MIRROR" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvMirrored.pm";
};

subtest 'a project without a mirror line' => sub {
    $app->write_cpanfile("requires 'Bead::Test::EnvMirrored';\n");
    $app->cmd($bead, 'install');
    is $app->exit_code, 0, "installs from BEAD_MIRROR" or diag $app->stderr;
    $app->cmd($bead, "exec", "perl", "-MBead::Test::EnvMirrored", "-e", 'print $Bead::Test::EnvMirrored::VERSION');
    is $app->stdout, "1";
};

done_testing;
