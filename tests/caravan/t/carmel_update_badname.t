# caravan: caravan update succeeds, keeping the version, when a dist's main module (from a bad
# NAME in its Makefile.PL) isn't on CPAN. From Carmel's t/update_badname.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan update from main module with version = 0/undef' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'CPAN::Test::Dummy::Perl5::MakeMakerBadName', '== 0.02';
EOF

    $app->run_ok("install");
    $app->run_ok("update");
    # ported: Carmel warned "Can't find CPAN::Test::Dummy::Perl5::MakeMakerBadName::NonExistent
    # on CPAN"; caravan says nothing of it
    is $app->snapshot->find("CPAN::Test::Dummy::Perl5::MakeMakerBadName")->name,
      "CPAN-Test-Dummy-Perl5-MakeMakerBadName-0.02", "the snapshot keeps 0.02";

    $app->run("exec", "perl", "-MCPAN::Test::Dummy::Perl5::MakeMakerBadName", "-e",
              'print CPAN::Test::Dummy::Perl5::MakeMakerBadName->VERSION');
    is $app->stdout, "0.02", "exec loads 0.02" or diag $app->stderr;
};

done_testing;
