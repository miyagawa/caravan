# local/ has cpanm's install records, which Carton builds cpanfile.snapshot from: a dist
# without one is dropped from the snapshot by the next `carton install`
use strict;
use Test::More;
use Bead::Test::CLI 'carton';
use JSON::PP;
use Path::Tiny;

my $app = cli();
$app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.12';
EOF

$app->run_ok("install");

my($record) = glob $app->dir . "/local/lib/perl5/*/.meta/Try-Tiny-0.12/install.json";
ok $record && -f $record, "install.json in local/'s .meta";
my $meta = JSON::PP::decode_json(path($record)->slurp_raw);
is $meta->{dist}, "Try-Tiny-0.12";
is $meta->{pathname}, "D/DO/DOY/Try-Tiny-0.12.tar.gz";
ok exists $meta->{provides}{"Try::Tiny"}, "provides Try::Tiny";
(my $mymeta = $record) =~ s/install\.json$/MYMETA.json/;
ok -f $mymeta, "MYMETA.json beside it";

done_testing;
