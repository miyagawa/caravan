# caravan: a dist without META provides gets its provides from scanning its .pm files, skipping
# the ones PAUSE ignores (t/, inc/). From cpanminus's xt/pmfiles_pause_ignores.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

{
    $app->run("lib", "install", "-L", "lib", "dist:DSKOLL/IO-stringy-2.110.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    my $data = installed($lib)->{"IO-stringy-2.110"};
    is $data->{name}, "IO::Stringy";
    is $data->{version}, '2.110';

    # pmfiles in t/ should be excluded
    ok !$data->{provides}{"Common"};
    ok !$data->{provides}{"ExtUtils::TBone"};
}

{
    $app->run("lib", "install", "-L", "lib", 'Test::TCP@2.00');
    is $app->exit_code, 0 or diag $app->stderr;
    my $data = installed($lib)->{"Test-TCP-2.00"};
    ok $data, "Test-TCP-2.00 installed";
    ok !$data->{provides}{MyBuilder}, "not inc/MyBuilder.pm";
}

done_testing;
