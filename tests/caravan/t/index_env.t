# caravan: CARAVAN_DEFAULT_INDEX replaces public CPAN, and CARAVAN_INDEX names indexes asked before
# it, for caravan lib install and a project alike; --default-index wins over the environment
# (PER-239). CARAVAN_MIRROR and CARAVAN_MIRROR_ONLY are gone: set, they fail the run, naming
# what replaces them (caravan cpanm too: it runs caravan lib install).
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $caravan = Caravan::Test::caravan_bin();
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
darkpan('envpan', 'Caravan-Test-EnvMirrored', 'Caravan::Test::EnvMirrored');
darkpan('otherpan', 'Caravan-Test-EnvOther', 'Caravan::Test::EnvOther');

delete local $ENV{PERL_CPANM_OPT};

subtest 'CARAVAN_DEFAULT_INDEX: caravan lib install' => sub {
    # a directory, taken against the working directory
    local $ENV{CARAVAN_DEFAULT_INDEX} = "envpan";
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run('lib', 'install', '-L', $lib, 'Caravan::Test::EnvMirrored');
    is $app->exit_code, 0, "installs from CARAVAN_DEFAULT_INDEX" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Caravan/Test/EnvMirrored.pm";

    $app->run('lib', 'install', '--default-index', $dir->child('otherpan'), '-L', $lib, 'Caravan::Test::EnvMirrored');
    isnt $app->exit_code, 0, "--default-index wins over it";
    like $app->stderr, qr/Couldn't find module or a distribution Caravan::Test::EnvMirrored/ or diag $app->stderr;

    $app->run('lib', 'install', '-i', $dir->child('otherpan'), '-L', $lib, 'Caravan::Test::EnvOther', 'Caravan::Test::EnvMirrored');
    is $app->exit_code, 0, "-i adds an index ahead of the default" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Caravan/Test/EnvOther.pm";
};

subtest 'CARAVAN_INDEX and CARAVAN_DEFAULT_INDEX: a project' => sub {
    local $ENV{CARAVAN_DEFAULT_INDEX} = "envpan";
    local $ENV{CARAVAN_INDEX} = $dir->child('otherpan')->stringify;
    $app->write_cpanfile("requires 'Caravan::Test::EnvMirrored';\nrequires 'Caravan::Test::EnvOther';\n");
    $app->run('install');
    is $app->exit_code, 0, "installs from both" or diag $app->stderr;
    $app->run("exec", "perl", "-MCaravan::Test::EnvMirrored", "-MCaravan::Test::EnvOther", "-e", 'print $Caravan::Test::EnvMirrored::VERSION');
    is $app->stdout, "1";
};

subtest 'CARAVAN_MIRROR and CARAVAN_MIRROR_ONLY are gone' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "CARAVAN_MIRROR=envpan", $caravan, 'lib', 'install', '-L', $lib, 'Caravan::Test::EnvMirrored');
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: CARAVAN_MIRROR is gone: CARAVAN_DEFAULT_INDEX=URL replaces public CPAN/m or diag $app->stderr;
    $app->cmd("env", "CARAVAN_MIRROR_ONLY=1", $caravan, 'install');
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: CARAVAN_MIRROR_ONLY=1 is gone: set the mirror as the default index/m or diag $app->stderr;
    # =0 or empty asks for nothing: as if unset
    for my $off ("CARAVAN_MIRROR_ONLY=0", "CARAVAN_MIRROR_ONLY=") {
        $app->cmd("env", $off, $caravan, 'list');
        unlike $app->stderr, qr/CARAVAN_MIRROR_ONLY/, "$off: caravan list" or diag $app->stderr;
        $app->cmd("env", $off, $caravan, 'cpanm', '--version');
        is $app->exit_code, 0, "$off: caravan cpanm" or diag $app->stdout, $app->stderr;
    }
    $app->cmd("env", "CARAVAN_MIRROR=envpan", $caravan, 'cpanm', '-L', $lib, 'Caravan::Test::EnvMirrored');
    is $app->exit_code, 2, "caravan cpanm too";
    like $app->stderr, qr/^error: CARAVAN_MIRROR is gone: CARAVAN_DEFAULT_INDEX=URL replaces public CPAN/m or diag $app->stdout, $app->stderr;
    $app->run('lib', 'install', '--mirror', 'envpan', '-L', $lib, 'Caravan::Test::EnvMirrored');
    isnt $app->exit_code, 0;
    like $app->stderr, qr/caravan lib install --mirror is gone: -i URL \(--index\)/ or diag $app->stderr;
};

subtest 'the cpanm alias: --mirror-only --mirror URL wins over the environment' => sub {
    local $ENV{CARAVAN_DEFAULT_INDEX} = "envpan";
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run('cpanm', '-n', '--mirror-only', '--mirror', $dir->child('otherpan'), '-L', $lib, 'Caravan::Test::EnvOther');
    is $app->exit_code, 0, "--mirror" or diag $app->stdout, $app->stderr;
    ok -f "$lib/lib/perl5/Caravan/Test/EnvOther.pm";
};

# a file:// index is read again each run, whatever its mtime: a module added to it since
# the last run (with an index older than the last read) is found. From cpm's
# 21_resolver_option.t.
subtest 'a file:// index that changed since the last run' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    my $url = "file://" . $dir->child('growpan');
    my $index = $dir->child('growpan/modules/02packages.details.txt.gz');
    darkpan('growpan', 'Caravan-Test-GrowOne', 'Caravan::Test::GrowOne');
    utime time - 86400, time - 86400, "$index";
    $app->run_ok('lib', 'install', '-L', $lib, '--default-index', $url, 'Caravan::Test::GrowOne');
    ok -f "$lib/lib/perl5/Caravan/Test/GrowOne.pm", "the index's module";

    darkpan('growpan', 'Caravan-Test-GrowTwo', 'Caravan::Test::GrowTwo');
    utime time - 3600, time - 3600, "$index";
    $app->run('lib', 'install', '-L', $lib, '--default-index', $url, 'Caravan::Test::GrowTwo');
    is $app->exit_code, 0, "a module added since is found" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Caravan/Test/GrowTwo.pm", "and installed";
};

done_testing;
