# bead: BEAD_DEFAULT_INDEX replaces public CPAN, and BEAD_INDEX names indexes asked before
# it, for bead lib install and a project alike; --default-index wins over the environment
# (PER-239). BEAD_MIRROR and BEAD_MIRROR_ONLY are gone: set, they fail the run, naming
# what replaces them, the front ends' --mirror for bead cpanm and bead cpm.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'bead';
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

subtest 'BEAD_DEFAULT_INDEX: bead lib install' => sub {
    # a directory, taken against the working directory
    local $ENV{BEAD_DEFAULT_INDEX} = "envpan";
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run('lib', 'install', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 0, "installs from BEAD_DEFAULT_INDEX" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvMirrored.pm";

    $app->run('lib', 'install', '--default-index', $dir->child('otherpan'), '-L', $lib, 'Bead::Test::EnvMirrored');
    isnt $app->exit_code, 0, "--default-index wins over it";
    like $app->stderr, qr/Couldn't find module or a distribution Bead::Test::EnvMirrored/ or diag $app->stderr;

    $app->run('lib', 'install', '-i', $dir->child('otherpan'), '-L', $lib, 'Bead::Test::EnvOther', 'Bead::Test::EnvMirrored');
    is $app->exit_code, 0, "-i adds an index ahead of the default" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvOther.pm";
};

subtest 'BEAD_INDEX and BEAD_DEFAULT_INDEX: a project' => sub {
    local $ENV{BEAD_DEFAULT_INDEX} = "envpan";
    local $ENV{BEAD_INDEX} = $dir->child('otherpan')->stringify;
    $app->write_cpanfile("requires 'Bead::Test::EnvMirrored';\nrequires 'Bead::Test::EnvOther';\n");
    $app->run('install');
    is $app->exit_code, 0, "installs from both" or diag $app->stderr;
    $app->run("exec", "perl", "-MBead::Test::EnvMirrored", "-MBead::Test::EnvOther", "-e", 'print $Bead::Test::EnvMirrored::VERSION');
    is $app->stdout, "1";
};

subtest 'BEAD_MIRROR and BEAD_MIRROR_ONLY are gone' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "BEAD_MIRROR=envpan", $bead, 'lib', 'install', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: BEAD_MIRROR is gone: BEAD_DEFAULT_INDEX=URL replaces public CPAN/m or diag $app->stderr;
    $app->cmd("env", "BEAD_MIRROR_ONLY=1", $bead, 'install');
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: BEAD_MIRROR_ONLY=1 is gone: set the mirror as the default index/m or diag $app->stderr;
    # =0 or empty asks for nothing: as if unset
    for my $off ("BEAD_MIRROR_ONLY=0", "BEAD_MIRROR_ONLY=") {
        $app->cmd("env", $off, $bead, 'list');
        unlike $app->stderr, qr/BEAD_MIRROR_ONLY/, "$off: bead list" or diag $app->stderr;
        $app->cmd("env", $off, $bead, 'cpanm', '--version');
        is $app->exit_code, 0, "$off: bead cpanm" or diag $app->stdout, $app->stderr;
    }
    $app->cmd("env", "BEAD_MIRROR=envpan", $bead, 'cpanm', '-L', $lib, 'Bead::Test::EnvMirrored');
    is $app->exit_code, 2, "bead cpanm too";
    like $app->stdout . $app->stderr, qr/BEAD_MIRROR is gone: name the mirror with --mirror URL/ or diag $app->stdout, $app->stderr;
    $app->run('lib', 'install', '--mirror', 'envpan', '-L', $lib, 'Bead::Test::EnvMirrored');
    isnt $app->exit_code, 0;
    like $app->stderr, qr/bead lib install --mirror is gone: -i URL \(--index\)/ or diag $app->stderr;
};

subtest 'the front ends: their own --mirror' => sub {
    local $ENV{BEAD_DEFAULT_INDEX} = "envpan";
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run('cpanm', '-n', '--mirror-only', '--mirror', $dir->child('otherpan'), '-L', $lib, 'Bead::Test::EnvOther');
    is $app->exit_code, 0, "--mirror" or diag $app->stdout, $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/EnvOther.pm";
    $app->cmd("env", "-u", "CI", $bead, 'cpm', 'install', '--mirror-only', '--mirror', $dir->child('otherpan'), '-L', $lib, 'Bead::Test::EnvOther');
    is $app->exit_code, 0, "bead cpm" or diag $app->stderr;
};

# a file:// index is read again each run, whatever its mtime: a module added to it since
# the last run (with an index older than the last read) is found. From cpm's
# 21_resolver_option.t.
subtest 'a file:// index that changed since the last run' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    my $url = "file://" . $dir->child('growpan');
    my $index = $dir->child('growpan/modules/02packages.details.txt.gz');
    darkpan('growpan', 'Bead-Test-GrowOne', 'Bead::Test::GrowOne');
    utime time - 86400, time - 86400, "$index";
    $app->run_ok('lib', 'install', '-L', $lib, '--default-index', $url, 'Bead::Test::GrowOne');
    ok -f "$lib/lib/perl5/Bead/Test/GrowOne.pm", "the index's module";

    darkpan('growpan', 'Bead-Test-GrowTwo', 'Bead::Test::GrowTwo');
    utime time - 3600, time - 3600, "$index";
    $app->run('lib', 'install', '-L', $lib, '--default-index', $url, 'Bead::Test::GrowTwo');
    is $app->exit_code, 0, "a module added since is found" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/GrowTwo.pm", "and installed";
};

done_testing;
