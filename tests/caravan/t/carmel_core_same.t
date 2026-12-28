# caravan: a snapshot entry for a core module at the version this perl's core has
# (HTTP-Tiny 0.076 on perl 5.34) is left to core: the install succeeds without building it,
# the snapshot keeps it, and caravan list marks it as core's. From Carmel's t/core_same.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

use Module::CoreList;

plan skip_all => "perl $] has HTTP::Tiny ne 0.076"
  if $Module::CoreList::version{$]}{"HTTP::Tiny"} ne "0.076";

subtest "should ignore the same version" => sub {
    my $app = cli();

    $app->write_file('cpanfile.snapshot', <<EOF);
# carton snapshot format: version 1.0
DISTRIBUTIONS
  HTTP-Tiny-0.076
    pathname: D/DA/DAGOLDEN/HTTP-Tiny-0.076.tar.gz
    provides:
      HTTP::Tiny 0.076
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

    $app->run_ok("install");
    unlike $app->stderr, qr/HTTP::Tiny(?!ish)|HTTP-Tiny-/, "nothing said or built for HTTP::Tiny: core's is the same version";
    ok $app->snapshot->find('HTTP::Tinyish'), "HTTP::Tinyish is in the snapshot";
    is $app->snapshot->find('HTTP::Tiny')->name, "HTTP-Tiny-0.076", "and the snapshot keeps HTTP-Tiny-0.076";

    $app->run_ok("list");
    like $app->stdout, qr/^HTTP::Tiny \(0\.076, core; cpanfile\.snapshot pins HTTP-Tiny-0\.076\)$/m, "list marks it";
    like $app->stdout, qr/^HTTP::Tinyish \(/m;

    $app->run_ok("exec", "perl", "-MHTTP::Tiny", "-e", 'print HTTP::Tiny->VERSION');
    is $app->stdout, "0.076", "exec loads core's HTTP::Tiny";
};

done_testing;
