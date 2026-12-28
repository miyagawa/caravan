# caravan: a git URL's password or token (https://user:PASSWORD@host, https://TOKEN@host) is
# masked wherever caravan shows the URL: on the terminal, in JSON events and in build.log. So is
# a signed archive URL's query (?token=...), and a git ref stays readable.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use File::Find ();

my $app = cli(clean => 1);
my $dir = $app->dir;

# nothing listens on port 1: the clone fails at once
my @urls = ("https://alice:s3cretPW\@127.0.0.1:1/priv.git", "https://t0kenVALUE\@127.0.0.1:1/other.git");

my $leaks = sub {
    my($what) = @_;
    my @found;
    File::Find::find(sub {
        return unless -f $_ && $_ ne 'cpanfile';
        open my $fh, '<', $_ or return;
        local $/;
        my $text = <$fh>;
        push @found, $File::Find::name if $text =~ /s3cretPW|t0kenVALUE/;
    }, "$dir");
    is_deeply \@found, [], "no file has the credentials ($what)";
};

$app->run("lib", "install", "-L", "lib", map "git+$_", @urls);
isnt $app->exit_code, 0, "the clones fail";
my $out = $app->stdout . $app->stderr;
unlike $out, qr/s3cretPW|t0kenVALUE/, "not on the terminal" or diag $out;
like $out, qr{https://alice:\*\*\*\*\*\@127\.0\.0\.1:1/priv\.git}, "the password is masked";
like $out, qr{https://\*\*\*\*\*\@127\.0\.0\.1:1/other\.git}, "the token is masked";
$leaks->("caravan lib install");

{
    local $ENV{CARAVAN_EVENTS} = "json";
    $app->run("lib", "install", "-L", "lib", "git+$urls[0]");
}
unlike $app->stdout . $app->stderr, qr/s3cretPW/, "not in the JSON events" or diag $app->stdout;
like $app->stdout, qr/"event":"started"/, "events were printed";

# a signed archive URL and a git ref: the query is masked, the ref isn't
$app->run("lib", "install", "-L", "lib", "https://127.0.0.1:1/Foo-1.0.tar.gz?token=t0kenVALUE", "git+$urls[0]#v1.2");
isnt $app->exit_code, 0, "the fetches fail";
unlike $app->stdout . $app->stderr, qr/s3cretPW|t0kenVALUE/, "the query value isn't shown" or diag $app->stderr;
like $app->stderr, qr{^error: couldn't install https://127\.0\.0\.1:1/Foo-1\.0\.tar\.gz\?token=\*\*\*\*\*, git\+https://alice:\*\*\*\*\*\@127\.0\.0\.1:1/priv\.git#v1\.2$}m, "the final error names both, masked" or diag $app->stderr;
$leaks->("a signed URL");

$app->write_cpanfile("requires 'Priv', git => '$urls[0]';\n");
$app->run("install", "-v");
isnt $app->exit_code, 0, "the install fails";
unlike $app->stdout . $app->stderr, qr/s3cretPW/, "caravan install doesn't show it" or diag $app->stderr;
$leaks->("caravan install");

done_testing;
