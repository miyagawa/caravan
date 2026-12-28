# bead: installing a module that's already in -L DIR: the newest release is up to date,
# an older release given exactly replaces it, a plain install upgrades it again,
# --reinstall rebuilds it, and an index whose release is older than the one installed
# leaves it alone. From cpm's xt/23_same_module.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;
use HTTP::Tinyish;
use CPAN::Meta::YAML;

my $latest = do {
    my $url = 'https://cpanmetadb.plackperl.org/v1.0/package/Parallel::Pipes';
    my $res = HTTP::Tinyish->new->get($url);
    die "$res->{status} $res->{reason}, $url\n" if !$res->{success};
    my $yaml = CPAN::Meta::YAML->read_string($res->{content});
    $yaml->[0]{version};
};
note "latest Parallel::Pipes is $latest";

my $app = cli(own_home => 1);
my $dir = $app->dir;
my $install_json = sub {
    my ($lib) = @_;
    my ($f) = glob "$lib/lib/perl5/*/.meta/Parallel-Pipes-*/install.json";
    $f;
};

subtest up_to_date => sub {
    my $lib = $dir->child("uptodate");
    $app->run("lib", "install", "-L", "uptodate", "Parallel::Pipes\@$latest");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), $latest, "Parallel-Pipes $latest is installed";

    my @before = stat $install_json->($lib);
    $app->run("lib", "install", "-L", "uptodate", "Parallel::Pipes");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stdout . $app->stderr, qr/^Parallel::Pipes is up to date\. \(\Q$latest\E\)$/m, "Parallel::Pipes is up to date";
    my @after = stat $install_json->($lib);
    is "@after[1,9]", "@before[1,9]", "and left alone";
    is installed_version($lib, "Parallel-Pipes"), $latest;

    $app->run("lib", "install", "-L", "uptodate", "Parallel::Pipes\@0.102");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), "0.102", "an exact older release replaces it";
    is_deeply [ sort keys %{ installed($lib) } ], [ "Parallel-Pipes-0.102" ], "only that one is in the lib";

    $app->run("lib", "install", "-L", "uptodate", "Parallel::Pipes");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), $latest, "a plain install upgrades it to $latest";
    is_deeply [ sort keys %{ installed($lib) } ], [ "Parallel-Pipes-$latest" ], "only that one is in the lib";
    ok module_file($lib, "Parallel::Pipes");
};

subtest reinstall => sub {
    my $lib = $dir->child("reinstall");
    $app->run("lib", "install", "-L", "reinstall", "Parallel::Pipes");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), $latest, "Parallel-Pipes $latest is installed";

    $app->{home}->child("build.log")->remove;   # so the log read below is this run's
    $app->run("lib", "install", "-L", "reinstall", "--reinstall", "Parallel::Pipes");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^Building Parallel-Pipes-\Q$latest\E$/m, "--reinstall builds it again";
    is installed_version($lib, "Parallel-Pipes"), $latest, "and installs it";
    ok module_file($lib, "Parallel::Pipes");
};

subtest older_in_index => sub {
    # if the version installed is A and the index's newest is B, with A > B, B isn't installed
    my $lib = $dir->child("older");
    $app->run("lib", "install", "-L", "older", "Parallel::Pipes\@0.102");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), "0.102";

    my $repo = cpan_index($app, "repo", "Parallel::Pipes 0.101 S/SK/SKAJI/Parallel-Pipes-0.101.tar.gz");
    my @before = stat $install_json->($lib);
    $app->run("lib", "install", "-L", "older", "-i", $repo, "Parallel::Pipes");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Parallel-Pipes"), "0.102", "keeps 0.102";
    my @after = stat $install_json->($lib);
    is "@after[1,9]", "@before[1,9]", "and doesn't install it again";
    is_deeply [ sort keys %{ installed($lib) } ], [ "Parallel-Pipes-0.102" ];
};

done_testing;
