# caravan: a requirement written as a v-string (v0.1.0, == v0.1.0) finds the qv() release,
# on an empty build cache. From Carmel's t/lookup.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install with v-strings' => sub {
    my $app = cli(clean => 1);

    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::VersionQV', 'v0.1.0';
EOF

    $app->run_ok("install");
    # the main CLI's summary of what it installed is on stderr, so stderr is that summary
    # and nothing else (Carmel's `is $app->stderr, ''`: no warning)
    like $app->stderr, qr/^ \+ CPAN-Test-Dummy-Perl5-VersionQV v0\.1\.0$/m, "it says it installed the dist";
    is_deeply [ grep !/^(?:Installed \d+ dists? in \S+(?: \(built \d+\))?| \+ \S+ \S+)$/, split /\n/, $app->stderr ], [],
      "stderr has only the summary" or diag $app->stderr;
    like $app->build_log, qr/CPAN-Test-Dummy-Perl5-VersionQV-v0\.1\.0/, "built on this run";
    is $app->snapshot->find('CPAN::Test::Dummy::Perl5::VersionQV')->name, "CPAN-Test-Dummy-Perl5-VersionQV-v0.1.0";

    $app->run_ok("list");
    like $app->stdout, qr/^CPAN::Test::Dummy::Perl5::VersionQV \(0\.001000\)$/m;

    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::VersionQV', '== v0.1.0';
EOF

    $app->run_ok("list");
    like $app->stdout, qr/^CPAN::Test::Dummy::Perl5::VersionQV \(0\.001000\)$/m;
    $app->run_ok("install", "--frozen");
    $app->run_ok("exec", "perl", "-MCPAN::Test::Dummy::Perl5::VersionQV", "-e", 'print CPAN::Test::Dummy::Perl5::VersionQV->VERSION');
    is $app->stdout, "v0.1.0", "exec loads v0.1.0";
};

done_testing;
