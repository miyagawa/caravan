# caravan: a requirement on a submodule with `version: undef` (VersionBump::Undef) keeps the
# snapshot's release, and rebuilds it when its build is gone from the build cache. From
# Carmel's t/provides_zero.t (a build cache of its own, so deleting a build touches no
# other test's).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install picks up the right version' => sub {
    my $app = cli(own_home => 1);

    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::VersionBump', '== 0.01';
EOF

    $app->run_ok("install");
    is( ($app->snapshot->distributions)[0]->name, "CPAN-Test-Dummy-Perl5-VersionBump-0.01", "the snapshot pins 0.01" );

    # blow away the artifact
    my $artifact = $app->repo->find('CPAN::Test::Dummy::Perl5::VersionBump', '== 0.01');
    ok $artifact, "the build of 0.01 is in the build cache" or return;
    $artifact->path->remove_tree({ safe => 0 });
    ok !$app->repo->find('CPAN::Test::Dummy::Perl5::VersionBump', '== 0.01'), "and it's gone";

    # depend on submodule with version: undef
    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::VersionBump::Undef';
EOF

    $app->run_ok("install");

    unlike $app->stderr, qr/Can't find an artifact for CPAN::Test::Dummy::Perl5::VersionBump::Undef/;
    is( ($app->snapshot->distributions)[0]->name, "CPAN-Test-Dummy-Perl5-VersionBump-0.01",
        "snapshot version is restored" );
    like $app->build_log, qr/CPAN-Test-Dummy-Perl5-VersionBump-0\.01/, "0.01 is rebuilt";
    $app->run_ok("exec", "perl", "-MCPAN::Test::Dummy::Perl5::VersionBump::Undef", "-MCPAN::Test::Dummy::Perl5::VersionBump",
        "-e", 'print $INC{"CPAN/Test/Dummy/Perl5/VersionBump/Undef.pm"} ? CPAN::Test::Dummy::Perl5::VersionBump->VERSION : "missing"');
    is $app->stdout, "0.01", "exec loads the submodule from 0.01";
};

done_testing;
