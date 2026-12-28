# caravan: install.json's provides lists each package a dist's META provides, a package in a
# file named for another one included. From cpanminus's xt/provides.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "CPAN::Test::Dummy::Perl5::DifferentProvides");
is $app->exit_code, 0 or diag $app->stderr;
my $data = installed($lib)->{"CPAN-Test-Dummy-Perl5-DifferentProvides-0.01"};
is $data->{name}, "CPAN::Test::Dummy::Perl5::DifferentProvides";
is_deeply $data->{provides}, {
    'CPAN::Test::Dummy::Perl5::DifferentProvides' => {
        file => "lib/CPAN/Test/Dummy/Perl5/DifferentProvides.pm",
        version => "0.01",
    },
    'CPAN::Test::Dummy::Perl5::DifferentProvides::B' => {
        file => "lib/CPAN/Test/Dummy/Perl5/DifferentProvides/B.pm",
        version => "0.01",
    },
};

done_testing;
