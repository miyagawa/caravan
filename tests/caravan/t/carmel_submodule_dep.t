# caravan: a dependency on a module with no version (VersionBump::Undef) keeps the version
# the cpanfile pins for its dist, with no snapshot and with one. From Carmel's
# t/submodule_dep.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'depends on submodules with version undef' => sub {
    my $app = cli();

    # Dep::UndefModule depend on VersionBump::Undef

    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::VersionBump', '== 0.01';
requires 'CPAN::Test::Dummy::Perl5::Deps::UndefModule';
EOF

    $app->run_ok("install");
    $app->dir->child("cpanfile.snapshot")->remove;

    # because it could be random, run it twice: without a snapshot, then with one
    for (1..2) {
        $app->run_ok("install");
        like $app->stderr, qr/\(all reused\)|^Up to date/m, "the builds are reused";
        my $s = $app->snapshot;
        like $s->find("CPAN::Test::Dummy::Perl5::Deps::UndefModule")->name, qr/^CPAN-Test-Dummy-Perl5-Deps-UndefModule-/;
        is $s->find("CPAN::Test::Dummy::Perl5::VersionBump")->name, "CPAN-Test-Dummy-Perl5-VersionBump-0.01";
        is $s->find("CPAN::Test::Dummy::Perl5::VersionBump::Undef")->name, "CPAN-Test-Dummy-Perl5-VersionBump-0.01";
        my @bump = grep { $_->name =~ /^CPAN-Test-Dummy-Perl5-VersionBump-/ } $s->distributions;
        is @bump, 1, "no VersionBump 0.02";

        $app->run("exec", "perl", "-MCPAN::Test::Dummy::Perl5::Deps::UndefModule",
                  "-MCPAN::Test::Dummy::Perl5::VersionBump", "-e", 'print CPAN::Test::Dummy::Perl5::VersionBump->VERSION');
        is $app->stdout, "0.01", "exec loads VersionBump 0.01" or diag $app->stderr;
    }
};

done_testing;
