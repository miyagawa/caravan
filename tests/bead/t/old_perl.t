# bead: every command refuses a target perl older than 5.12 (PER-146), however it's chosen
# (.perl-version, --perl, BEAD_PERL, PATH), saying which perl and the minimum, before it
# builds or changes anything. Before 5.12, upgraded dual-life modules are installed into the
# core directory, which bead can't hide.
use strict;
use File::Basename ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $perl = Bead::Test::old_perl() or plan skip_all => "needs a perl older than 5.12 (BEAD_TEST_OLD_PERL)";
my $bead = Bead::Test::bead_bin();
my $bin = File::Basename::dirname($perl);
my $why = qr/perl 5\.\d+\.\d+ \(\Q$perl\E\) is too old for bead: it needs perl 5\.12 or newer \(5\.24 or newer is supported\)$/;
# bead's own commands say error:, the front ends as before
my $refused = qr/^error: $why/m;
my $front_refused = qr/^(?:! )?$why/m;

my $refuses = sub {
    my($app, $what, @cmd) = @_;
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    $app->cmd($bead, @cmd);
    isnt $app->exit_code, 0, "$what fails";
    my $re = $cmd[0] =~ /^(?:cpanm|cpm|carmel|carton)$/ ? $front_refused : $refused;
    like $app->stderr, $re, "$what names the perl and the minimum" or diag $app->stdout, $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Building|Successfully installed/, "$what builds nothing";
};

subtest 'pinned in .perl-version' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->write_file('.perl-version', "$perl\n");
    $refuses->($app, $_->[0], @{$_->[1]}) for
        ['install', ['install']],
        ['run', ['run', 'perl', '-e', '1']],
        ['carmel install', ['carmel', 'install']],
        ['carton install', ['carton', 'install']];
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    $refuses->($app, 'add', 'add', 'Test::Fatal');
    is $app->dir->child('cpanfile')->slurp, $cpanfile, "add leaves the cpanfile as it was";
};

subtest 'given with --perl or BEAD_PERL, or first on PATH' => sub {
    my $app = cli();
    $refuses->($app, 'cpanm --perl', 'cpanm', '--perl', $perl, '-nL', 'l', 'Try::Tiny');
    $refuses->($app, 'lib install --perl', 'lib', 'install', '--perl', $perl, '-L', 'l', 'Try::Tiny');
    $refuses->($app, 'tool install --perl', 'tool', 'install', '--perl', $perl, 'App::cpanminus');
    {
        local $ENV{BEAD_PERL} = $perl;
        $refuses->($app, 'cpm install -g with BEAD_PERL', 'cpm', 'install', '-g', 'Try::Tiny');
    }
    {
        local $ENV{PATH} = "$bin:$ENV{PATH}";
        $refuses->($app, 'cpanm', 'cpanm', '-nL', 'l', 'Try::Tiny');
        $refuses->($app, 'cpm install -L', 'cpm', 'install', '-L', 'l', 'Try::Tiny');
    }
    ok !$app->dir->child('l')->exists, "nothing is installed";
};

subtest 'bead perl' => sub {
    my $app = cli();
    $app->cmd($bead, 'perl', 'pin', $perl);
    isnt $app->exit_code, 0, "pin fails";
    like $app->stderr, $refused, "naming the perl and the minimum";
    ok !$app->dir->child('.perl-version')->exists, "and pins nothing";

    $app->cmd($bead, 'perl', 'install', '5.10');
    isnt $app->exit_code, 0, "install 5.10 fails";
    like $app->stderr, qr/perl 5\.10 is too old for bead: it needs perl 5\.12 or newer/, "before downloading";
};

done_testing;
