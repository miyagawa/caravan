# caravan: a cpanfile requirement written as a v-string (v1.45.0) installs. From cpm's
# xt/16_cpanfile_v.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use version;

my $app = cli();
$app->write_cpanfile("requires 'Geo::IP', v1.45.0;\n");
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;

my ($geo) = grep { $_->name =~ /^Geo-IP-[\d.]+$/ } $app->snapshot->distributions;
ok $geo, "Geo-IP is in the snapshot";
$app->run("exec", "--", "perl", "-MGeo::IP", "-e", 'print $Geo::IP::VERSION');
is $app->exit_code, 0 or diag $app->stderr;
ok(version->parse($app->stdout) >= version->parse("v1.45.0") && $geo->name eq "Geo-IP-" . $app->stdout, "Geo::IP " . $app->stdout . " (>= v1.45.0) on \@INC");

done_testing;
