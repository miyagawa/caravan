# caravan: exec warns when it would run a different perl than the project was installed for
# (PER-81; Carton #98, #128, #213)
use strict;
use Test::More;
use JSON::PP;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");

my $env = $app->dir->child('.caravan/env.json');
my $j = decode_json($env->slurp);
ok $j->{perl}{version} && $j->{perl}{archname} && $j->{perl}{path}, "env.json records the perl";

$app->run_ok("exec", "perl", "-e", "1");
unlike $app->stderr, qr/was installed for perl/, "the same perl: no warning";

# as if installed with another perl
$j->{perl}{version} = "5.8.1";
$j->{perl}{path} = "/nonexistent/perl";
$env->spew(encode_json($j));
$app->run_ok("exec", "perl", "-e", "1");
like $app->stderr, qr/installed for perl 5\.8\.1 .* run `caravan install`/, "another perl: a warning";

done_testing;
