# caravan: a snapshot entry for a core module (HTTP::Tiny) older than this perl's core is
# left to core, and the snapshot keeps it; a newer one is installed and loaded, with or without a build of it in the
# build cache already; and a core module can still be pinned with ==. From Carmel's t/core.t
# (`carmel inject` is a `caravan lib install` that leaves the build in the cache).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

use Module::CoreList;

my $core = $Module::CoreList::version{$]}{"HTTP::Tiny"};
plan skip_all => "perl $] has HTTP::Tiny eq 0.056"
  if $core eq "0.056";

for my $version (qw( 0.056 0.078 )) {
    for my $clean (0, 1) {
        subtest "core modules in snapshots (HTTP::Tiny $version) clean=$clean" => sub { test_it($version, $clean) };
    }
}

subtest "core modules can still be pinned" => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'HTTP::Tiny', '== 0.056';
EOF
    $app->run_ok("install");
    is $app->snapshot->find('HTTP::Tiny')->name, "HTTP-Tiny-0.056", "the snapshot pins HTTP-Tiny-0.056";
    $app->run_ok("list");
    like $app->stdout, qr/^HTTP::Tiny \(0\.056\)$/m;
    $app->run_ok("exec", "perl", "-MHTTP::Tiny", "-e", 'print HTTP::Tiny->VERSION');
    is $app->stdout, "0.056", "exec loads the pin, not core's";
};

sub test_it {
    my($version, $clean) = @_;

    # a build cache of its own: with clean=1 it has no HTTP::Tiny build
    my $app = cli(own_home => 1);

    $app->write_file('cpanfile.snapshot', <<EOF);
# carton snapshot format: version 1.0
DISTRIBUTIONS
  HTTP-Tiny-$version
    pathname: D/DA/DAGOLDEN/HTTP-Tiny-$version.tar.gz
    provides:
      HTTP::Tiny $version
    requirements:
      Carp 0
      Fcntl 0
      IO::Socket 0
      MIME::Base64 0
      Socket 0
      Time::Local 0
      bytes 0
      perl 5.006
      strict 0
      warnings 0
EOF

    $app->write_cpanfile(<<EOF);
requires 'HTTP::Tinyish';
EOF

    my $is_new = $version > $core;

    if ($clean) {
        ok !$app->repo->find('HTTP::Tiny', "== $version"), "no build of HTTP::Tiny $version yet";
    } else {
        # pull the artifact: build it into the build cache
        $app->run_ok('lib', 'install', '-L', 'prebuilt', "HTTP::Tiny\@$version");
        ok $app->repo->find('HTTP::Tiny', "== $version"), "the build cache has HTTP::Tiny $version";
    }

    $app->run_ok("install");
    unlike $app->stderr, qr/Can't find an artifact for HTTP::Tiny|HTTP-Tiny-[\d.]+ \S* ?failed/;
    if ($is_new) {
        is $app->snapshot->find('HTTP::Tiny')->name, "HTTP-Tiny-$version", "the snapshot keeps HTTP-Tiny-$version";
    } else {
        is $app->snapshot->find('HTTP::Tiny')->name, "HTTP-Tiny-$version", "the snapshot keeps HTTP-Tiny-$version for the perls that need it";
        unlike $app->build_log, qr/HTTP-Tiny-\Q$version\E/, "HTTP-Tiny-$version isn't built" if $clean;
    }

    $app->run_ok("list");
    if ($is_new) {
        like $app->stdout, qr/^HTTP::Tiny \(\Q$version\E\)$/m;
    } else {
        like $app->stdout, qr/^HTTP::Tiny \(\Q$core\E, core; cpanfile\.snapshot pins HTTP-Tiny-\Q$version\E\)$/m, "list marks it as core's";
    }

    $app->run_ok("exec", "perl", "-MHTTP::Tiny", "-e", 'print HTTP::Tiny->VERSION');
    is $app->stdout, ($is_new ? $version : $core), "exec loads HTTP::Tiny " . ($is_new ? $version : "$core from core");
};

done_testing;
