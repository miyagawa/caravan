# caravan: a project's cpanfile with version ranges, an exact version, a git source at a
# ref, an archive url, dist => PAUSE paths (with a mirror) and a full BackPAN url; a
# second install builds nothing; a PAUSE path given as url => or a URL as dist => fails.
# From cpm's xt/17_cpanfile.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

sub dists {
    my $app = shift;
    +{ map { $_->name => $_ } $app->snapshot->distributions };
}

subtest ranges_git_url => sub {
    my $app = cli(own_home => 1);
    $app->write_cpanfile(<<'___');
requires 'CPAN::Mirror::Tiny', '< 0.05';
requires 'HTTP::Tinyish', '== 0.06';
requires 'App::ChangeShebang',
    git => 'https://github.com/skaji/change-shebang',
    ref => '0.05';
requires 'Try::Tiny',
    url => 'https://cpan.metacpan.org/authors/id/E/ET/ETHER/Try-Tiny-0.30.tar.gz';
___
    $app->run("install", "--local");
    is $app->exit_code, 0 or diag $app->stderr;
    my $d = dists($app);
    ok $d->{"CPAN-Mirror-Tiny-0.04"}, "CPAN-Mirror-Tiny 0.04 (< 0.05)";
    ok $d->{"HTTP-Tinyish-0.06"}, "HTTP-Tinyish 0.06 (== 0.06)";
    my ($cs) = grep /^App-ChangeShebang-/, keys %$d;
    ok $cs, "App-ChangeShebang from git";
    is $d->{"Try-Tiny-0.30"} && $d->{"Try-Tiny-0.30"}->pathname, "E/ET/ETHER/Try-Tiny-0.30.tar.gz", "Try-Tiny 0.30 from the url";

    my $file = $app->dir->child("local/lib/perl5/App/ChangeShebang.pm");
    my $want = q{our $VERSION = '0.05';};
    like $file->exists ? $file->slurp_raw : '', qr{\Q$want}, "the git ref's App::ChangeShebang is in local/";

    # 2nd time: everything is built and in place (a run with nothing to build makes no
    # work directory, so the first run's goes)
    $app->{home}->child("work")->remove_tree;
    $app->run("install", "--local");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Up to date \(\d+ dists\)$/m, "nothing to install";
    unlike $app->build_log, qr/^(?:Fetching|Configuring|Building)\b.*CPAN-Mirror-Tiny/m, "CPAN-Mirror-Tiny is not built again";
    unlike $app->build_log, qr/^(?:Fetching|Configuring|Building)\b.*HTTP-Tinyish/m, "nor HTTP-Tinyish";
    unlike $app->build_log, qr/^(?:Fetching|Configuring|Building)\b.*Try-Tiny/m, "nor Try-Tiny";
    unlike $app->build_log, qr/^(?:Configuring|Building)\b.*App-ChangeShebang/m, "nor App-ChangeShebang";
    like $file->exists ? $file->slurp_raw : '', qr{\Q$want}, "App::ChangeShebang is still in local/";
};

subtest dist_mirror_url => sub {
    my $app = cli(own_home => 1);
    $app->write_cpanfile(<<'___');
requires 'Path::Class', 0.26,
  dist => "KWILLIAMS/Path-Class-0.26.tar.gz";

# omit version specifier
requires 'Hash::MultiValue',
  dist => "MIYAGAWA/Hash-MultiValue-0.15.tar.gz";

# use dist + mirror
requires 'Cookie::Baker',
  dist => "KAZEBURO/Cookie-Baker-0.08.tar.gz",
  mirror => "http://www.cpan.org/";

# use the full URL
requires 'Try::Tiny', 0.28,
  url => "http://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz";
___
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    my $d = dists($app);
    is $d->{"Hash-MultiValue-0.15"} && $d->{"Hash-MultiValue-0.15"}->pathname, "M/MI/MIYAGAWA/Hash-MultiValue-0.15.tar.gz";
    is $d->{"Path-Class-0.26"} && $d->{"Path-Class-0.26"}->pathname, "K/KW/KWILLIAMS/Path-Class-0.26.tar.gz";
    is $d->{"Cookie-Baker-0.08"} && $d->{"Cookie-Baker-0.08"}->pathname, "K/KA/KAZEBURO/Cookie-Baker-0.08.tar.gz";
    like $app->build_log, qr!^Fetching \Qhttp://www.cpan.org/authors/id/K/KA/KAZEBURO/Cookie-Baker-0.08.tar.gz\E!m, "from the mirror given";
    is $d->{"Try-Tiny-0.28"} && $d->{"Try-Tiny-0.28"}->pathname, "E/ET/ETHER/Try-Tiny-0.28.tar.gz";
    like $app->build_log, qr!^Fetching \Qhttp://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz\E!m, "from the url given";
    $app->run("exec", "perl", "-MPath::Class", "-MHash::MultiValue", "-MCookie::Baker", "-MTry::Tiny", "-e",
        'print join " ", $Path::Class::VERSION, $Hash::MultiValue::VERSION, $Cookie::Baker::VERSION, $Try::Tiny::VERSION');
    is $app->stdout, "0.26 0.15 0.08 0.28", "each on \@INC" or diag $app->stderr;

    $app->{home}->child("work")->remove_tree;
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Up to date \(\d+ dists\)$/m, "nothing to install";
    unlike $app->build_log, qr/^(?:Fetching|Configuring|Building)\b/m, "nothing is built";
};

subtest bad_sources => sub {
    my $app = cli();
    $app->write_cpanfile(<<'___');
requires 'Path::Class', 0.26,
  url => "KWILLIAMS/Path-Class-0.26.tar.gz";
___
    $app->run("install");
    isnt $app->exit_code, 0, "a PAUSE path as url => fails";
    like $app->stderr, qr{Path::Class \(from file://\S+/KWILLIAMS/Path-Class-0\.26\.tar\.gz\) couldn't be fetched}, "it's a file path";

    $app->write_cpanfile(<<'___');
requires 'Try::Tiny', 0.28,
  dist => "http://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz";
___
    $app->run("install");
    isnt $app->exit_code, 0, "a URL as dist => fails";
    like $app->stderr, qr{Try::Tiny's dist: Invalid PAUSE path "http://backpan}, "it's not a PAUSE path";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "no snapshot is written";
};

done_testing;
